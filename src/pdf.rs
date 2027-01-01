//! PDF tools use fixed Poppler invocations. Neither model paths nor PDF metadata
//! become command arguments. Only explicit rendering publishes a workspace file.
use crate::files;
use reagent::session_api::{HostToolCall, HostToolOutcome};
use rustix::fs::{open, openat, Mode, OFlags};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const UNAVAILABLE: &str =
    "PDF tools unavailable. Install poppler-utils and util-linux on the server.";
const INVALID: &str = "Malformed or unsupported PDF. Try exporting a fresh PDF.";
const ENCRYPTED: &str = "Encrypted PDF. Please attach an unlocked copy.";
const LIMIT: &str = "PDF processing limit reached. Try a smaller or simpler PDF.";
const TEXT_BYTES: usize = 8192;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadPages {
    path: String,
    #[serde(default = "first")]
    start_page: u32,
    #[serde(default = "count")]
    max_pages: u32,
}
fn first() -> u32 {
    1
}
fn count() -> u32 {
    5
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Render {
    path: String,
    page: u32,
}

pub fn answer(folder: Option<&Path>, call: &HostToolCall) -> HostToolOutcome {
    match folder
        .ok_or("No chat folder available.")
        .and_then(|dir| inspect(dir, call))
    {
        Ok(data) => HostToolOutcome {
            ok: true,
            data,
            message: String::new(),
        },
        Err(message) => HostToolOutcome {
            ok: false,
            data: Value::Null,
            message: message.into(),
        },
    }
}

// Uploads are single names. Pin the directory and refuse symlinks, pipes and
// hard links before taking a bounded, private snapshot for all pages in this call.
fn snapshot(folder: &Path, path: &str) -> Result<File> {
    use std::os::unix::fs::MetadataExt;
    const MISSING: &str = "Expected a PDF file name in this chat's folder.";
    if !files::uploadable(path) || !path.to_ascii_lowercase().ends_with(".pdf") {
        return Err(MISSING);
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = open(folder, flags | OFlags::DIRECTORY, Mode::empty()).map_err(|_| MISSING)?;
    let file = File::from(
        openat(dir, path, flags | OFlags::NONBLOCK, Mode::empty()).map_err(|_| MISSING)?,
    );
    let meta = file.metadata().map_err(|_| MISSING)?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(MISSING);
    }
    let limit = files::MAX_UPLOAD as u64;
    if meta.len() > limit {
        return Err("PDF exceeds 20 MiB.");
    }
    let mut input = tempfile::tempfile().map_err(|_| UNAVAILABLE)?;
    if std::io::copy(&mut file.take(limit + 1), &mut input).map_err(|_| MISSING)? > limit {
        return Err("PDF exceeds 20 MiB.");
    }
    Ok(input)
}

fn inspect(folder: &Path, call: &HostToolCall) -> Result<Value> {
    let render = call.name == "render_pdf_page";
    let (path, start, count) = if render {
        let Render { path, page } = serde_json::from_value(call.arguments.clone())
            .map_err(|_| "Supply path and a positive page number.")?;
        (path, page, 1)
    } else {
        let args: ReadPages = serde_json::from_value(call.arguments.clone())
            .map_err(|_| "Supply path, optional start_page and max_pages (1-5).")?;
        (args.path, args.start_page, args.max_pages)
    };
    if start == 0 || !(1..=5).contains(&count) {
        return Err("Pages start at 1; request 1-5 pages.");
    }
    let mut input = snapshot(folder, &path)?;
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut run = |program: &str, args: &[&str]| {
        input.rewind().map_err(|_| UNAVAILABLE)?;
        poppler(
            input.try_clone().map_err(|_| UNAVAILABLE)?,
            program,
            args,
            call,
            deadline,
        )
    };
    let info = run("pdfinfo", &["-"])?;
    let info = String::from_utf8_lossy(&info);
    // Read from the end: arbitrary document metadata precedes these fields.
    let field = |key: &str| {
        info.lines()
            .rev()
            .find_map(|line| line.strip_prefix(key))
            .map(str::trim)
    };
    match field("Encrypted:") {
        Some("no") => (),
        Some(_) => return Err(ENCRYPTED),
        None => return Err(INVALID),
    }
    let total: u32 = field("Pages:")
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .ok_or(INVALID)?;
    if start > total {
        return Err("Page out of range. Read from page 1 to check total_pages.");
    }
    if render {
        let n = start.to_string();
        let png = run(
            "pdftoppm",
            &[
                "-f",
                &n,
                "-l",
                &n,
                "-scale-to",
                "1600",
                "-singlefile",
                "-png",
                "-",
            ],
        )?;
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(INVALID);
        }
        let saved = files::save(folder, &format!("pdf-page-{start}.png"), &png)
            .map_err(|_| "Could not save page preview.")?;
        return Ok(
            json!({"path":saved.path,"page":start,"total_pages":total,"inspect_with":"view_image"}),
        );
    }
    let end = total.min(start.saturating_add(count - 1));
    let mut pages = Vec::new();
    for page in start..=end {
        // Separate invocations preserve page numbers even for empty pages or
        // text containing form feeds. Never infer boundaries from document text.
        let n = page.to_string();
        let bytes = run(
            "pdftotext",
            &["-f", &n, "-l", &n, "-enc", "UTF-8", "-nopgbrk", "-", "-"],
        )?;
        pages.push(page_text(page, &String::from_utf8_lossy(&bytes)));
    }
    Ok(
        json!({"path":path,"total_pages":total,"pages":pages,"next_page":(end < total).then(|| end+1)}),
    )
}

fn page_text(page: u32, text: &str) -> Value {
    let text = text.trim();
    let mut item = json!({
        "page": page,
        "text": &text[..text.floor_char_boundary(TEXT_BYTES)],
        "truncated": text.len() > TEXT_BYTES,
    });
    if text.is_empty() {
        item["notice"] = json!("No extractable text. Possibly scanned, image-only or blank; use render_pdf_page then view_image if available.");
    }
    item
}

fn poppler(
    input: File,
    program: &str,
    args: &[&str],
    call: &HostToolCall,
    deadline: Instant,
) -> Result<Vec<u8>> {
    // Anonymous files avoid pipe deadlocks. Limit both output streams, address
    // space and CPU in the child, and wall time across the entire request.
    let mut output = tempfile::tempfile().map_err(|_| UNAVAILABLE)?;
    let mut errors = tempfile::tempfile().map_err(|_| UNAVAILABLE)?;
    let cap = if program == "pdftoppm" {
        10 << 20
    } else {
        1 << 20
    };
    let mut child = Command::new("/usr/bin/prlimit")
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C")
        .current_dir("/")
        .args([
            "--as=536870912",
            "--cpu=5",
            "--core=0",
            &format!("--fsize={cap}"),
            "--",
            program,
        ])
        .args(args)
        .stdin(input)
        .stdout(output.try_clone().map_err(|_| UNAVAILABLE)?)
        .stderr(errors.try_clone().map_err(|_| UNAVAILABLE)?)
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    let status = loop {
        let cancelled = call.cancelled.load(Ordering::Acquire);
        if cancelled || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if cancelled {
                "PDF read canceled."
            } else {
                LIMIT
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(UNAVAILABLE);
            }
        }
    };
    if !status.success() {
        errors.rewind().map_err(|_| UNAVAILABLE)?;
        let mut diagnostic = Vec::new();
        errors
            .take(4096)
            .read_to_end(&mut diagnostic)
            .map_err(|_| UNAVAILABLE)?;
        let message = String::from_utf8_lossy(&diagnostic);
        return Err(match status.code() {
            None => LIMIT,
            Some(126 | 127) => UNAVAILABLE,
            _ if message.starts_with("prlimit:") => UNAVAILABLE,
            _ if message.contains("password") => ENCRYPTED,
            _ => INVALID,
        });
    }
    output.rewind().map_err(|_| UNAVAILABLE)?;
    let mut bytes = Vec::new();
    output
        .take(cap)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 == cap {
        return Err(LIMIT);
    }
    Ok(bytes)
}

#[cfg(test)]
pub(crate) fn fixture(text: &str) -> Vec<u8> {
    use std::fmt::Write;
    let content = format!("BT /F1 12 Tf 10 80 Td ({text}) Tj ET");
    let mut pdf = String::from("%PDF-1.4\n");
    let mut xref = String::from("xref\n0 7\n0000000000 65535 f \n");
    for (i, object) in [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 300 100] >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> >>",
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
    ]
    .iter()
    .enumerate()
    {
        writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
    }
    let offset = pdf.len();
    write!(
        pdf,
        "{xref}trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF\n"
    )
    .unwrap();
    pdf.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, arguments: Value) -> HostToolCall {
        HostToolCall {
            name: name.into(),
            arguments,
            cancelled: Default::default(),
        }
    }

    #[test]
    fn reads_numbered_pages_and_renders_without_replacing_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        files::save(folder, "book.PDF", &fixture("Second page")).unwrap();
        let read = |args| inspect(folder, &call("read_pdf", args));
        let first = read(json!({"path":"book.PDF","max_pages":1})).unwrap();
        assert_eq!(first["total_pages"], 2);
        assert_eq!(first["next_page"], 2);
        assert!(first["pages"][0]["notice"]
            .as_str()
            .unwrap()
            .contains("scanned"));
        let second = read(json!({"path":"book.PDF","start_page":2})).unwrap();
        assert_eq!(
            second["pages"],
            json!([{"page":2,"text":"Second page","truncated":false}])
        );
        assert!(second["next_page"].is_null());
        assert!(read(json!({"path":"book.PDF","start_page":3})).is_err());
        files::save(folder, "pdf-page-1.png", b"original").unwrap();
        let result = inspect(
            folder,
            &call("render_pdf_page", json!({"path":"book.PDF","page":1})),
        )
        .unwrap();
        assert_eq!(result["path"], "pdf-page-1-2.png");
        let png = std::fs::read(folder.join("pdf-page-1-2.png")).unwrap();
        assert_eq!(
            png::Decoder::new(std::io::Cursor::new(png))
                .read_info()
                .unwrap()
                .info()
                .width,
            1600
        );
    }

    #[test]
    fn marks_truncation_without_splitting_unicode() {
        let prefix = "a".repeat(TEXT_BYTES - 1);
        assert_eq!(page_text(1, &format!("{prefix}b"))["truncated"], false);
        let page = page_text(1, &format!("{prefix}é"));
        assert_eq!(page["truncated"], true);
        assert_eq!(page["text"], prefix);
    }

    #[test]
    fn password_required_is_distinct_from_malformed() {
        let dir = tempfile::tempdir().unwrap();
        // A standard password dictionary with no valid empty-password entry.
        let pdf = String::from_utf8(fixture("private")).unwrap().replace(
            "trailer\n<<",
            "trailer\n<< /ID [(abcdefghijklmnop)(abcdefghijklmnop)] /Encrypt << /Filter /Standard /V 1 /R 2 /P -4 /O (01234567890123456789012345678901) /U (01234567890123456789012345678901) >>",
        );
        files::save(dir.path(), "locked.pdf", pdf.as_bytes()).unwrap();
        let request = call("read_pdf", json!({"path":"locked.pdf"}));
        assert_eq!(inspect(dir.path(), &request), Err(ENCRYPTED));
    }

    #[test]
    fn refuses_other_threads_links_invalid_ranges_and_large_or_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("chat");
        std::fs::create_dir(&folder).unwrap();
        let other = dir.path().join("other.pdf");
        std::fs::write(&other, fixture("secret")).unwrap();
        std::os::unix::fs::symlink(&other, folder.join("link.pdf")).unwrap();
        std::fs::hard_link(&other, folder.join("hard.pdf")).unwrap();
        for name in [
            "../other.pdf",
            other.to_str().unwrap(),
            "link.pdf",
            "hard.pdf",
            ".hidden.pdf",
        ] {
            assert!(snapshot(&folder, name).is_err());
        }
        let read = |args| inspect(&folder, &call("read_pdf", args));
        files::save(&folder, "bad.pdf", b"%PDF-1.4\nbroken").unwrap();
        for args in [
            json!({"path":"bad.pdf","max_pages":6}),
            json!({"path":"bad.pdf","start_page":0}),
            json!({"path":"bad.pdf","max_pages":0}),
        ] {
            assert!(read(args).unwrap_err().contains("1-5"));
        }
        assert_eq!(read(json!({"path":"bad.pdf"})), Err(INVALID));
        File::create(folder.join("big.pdf"))
            .unwrap()
            .set_len(files::MAX_UPLOAD as u64 + 1)
            .unwrap();
        assert_eq!(read(json!({"path":"big.pdf"})), Err("PDF exceeds 20 MiB."));
    }
}
