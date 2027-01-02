//! Import only immutable previews admitted by the conversation runtime. Never resolve a
//! tool-supplied URL, workspace path, inline payload, or nested MCP `structured_content.preview`.
use crate::activity::Action;
use reagent::session_api::{ContentBytes, EntryContent};
use rustix::fs::{open, openat, Mode, OFlags};
use serde::{Deserialize, Serialize};
use serde_json::{value::RawValue, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Cursor, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 512 * 1024;
const MAX_SIDE: u32 = 2048;
const MAX_PER_CALL: usize = 8;
const MAX_PER_REPLY: usize = 24;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    pub id: String,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captured_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub server: String,
    pub tool: String,
}

/// Bytes awaiting the same commit as their metadata. Deliberately not serializable or Debug.
pub struct Capture {
    pub id: String,
    pub png: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    sha256: String,
    mime_type: String,
    width: u32,
    height: u32,
    size_bytes: u64,
}

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn valid_id(id: &str) -> bool {
    lower_hex(id, 16)
}

/// Called once for a newly settled action in the current reply. Only tools that re:agent
/// itself allows to mint preview descriptors may reference its shared cache. Generated
/// images already have their own full-size display path; recall is not a new image result.
pub fn record(activity: &mut [Action], entry: &EntryContent, captures: &mut Vec<Capture>) {
    project(activity, entry, captures, |preview| {
        load(&cache_root()?, preview)
    });
}

fn project(
    activity: &mut [Action],
    entry: &EntryContent,
    captures: &mut Vec<Capture>,
    mut load: impl FnMut(&Preview) -> Option<Vec<u8>>,
) {
    let EntryContent::Tool {
        call_id,
        name,
        outcome,
    } = entry
    else {
        return;
    };
    if !outcome.ok
        || outcome.effect_unknown
        || outcome.code.bytes != b"ok"
        || call_id.omitted_bytes != 0
        || name.omitted_bytes != 0
        || !matches!(name.bytes.as_slice(), b"mcp_call" | b"view_image")
    {
        return;
    }
    let remaining = MAX_PER_REPLY.saturating_sub(activity.iter().map(|a| a.images.len()).sum());
    let Some(action) = activity.iter_mut().find(|a| {
        a.call_id.as_bytes() == call_id.bytes
            && a.tool.as_bytes() == name.bytes
            && a.state == "done"
    }) else {
        return;
    };
    let (data, previews_clipped) = result_fields(&outcome.data);
    let mcp = name.bytes == b"mcp_call";
    let mut unavailable = previews_clipped
        || (mcp
            && data["omitted"]
                .as_array()
                .is_some_and(|items| items.iter().any(|kind| kind == "image")));
    let mut admit = |value: &Value, metadata: &Value| {
        let Ok(preview) = Preview::deserialize(value) else {
            unavailable = true;
            return;
        };
        let Some(png) = load(&preview) else {
            unavailable = true;
            return;
        };
        let id = reagent::types::new_id();
        captures.push(Capture {
            id: id.clone(),
            png,
        });
        action.images.push(Image {
            id,
            width: preview.width,
            height: preview.height,
            label: label(&metadata["label"]),
            captured_at_ms: metadata["captured_at_ms"]
                .as_u64()
                .filter(|n| (1..=253_402_300_799_999).contains(n)),
        });
    };
    let limit = MAX_PER_CALL.min(remaining);
    // Prefer MCP's ordered previews over its single-image compatibility alias.
    // view_image and older results only publish `preview`.
    if let Some(previews) = data.get("previews") {
        if let Some(items) = previews.as_array() {
            for item in items.iter().take(limit) {
                // Result-level metadata can describe a lone descriptor, never a
                // whole batch or a clipped prefix that only looks like one image.
                let metadata = if mcp
                    && items.len() == 1
                    && !previews_clipped
                    && item.get("preview").is_none()
                {
                    &data["structured_content"]
                } else {
                    item
                };
                admit(item.get("preview").unwrap_or(item), metadata);
            }
            unavailable |= items.len() > limit;
        } else {
            unavailable = true;
        }
    } else if let Some(preview) = data.get("preview").filter(|v| !v.is_null()) {
        if limit > 0 {
            admit(
                preview,
                if mcp {
                    &data["structured_content"]
                } else {
                    &data
                },
            );
        } else {
            unavailable = true;
        }
    } else if !mcp {
        unavailable = true;
    }
    action.image_unavailable = unavailable;
    if mcp && (unavailable || !action.images.is_empty()) {
        action.image_source = source(&data);
    }
}

fn source(data: &Value) -> Option<Source> {
    let identifier = |value: &Value| {
        let s = value.as_str()?;
        (!s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
        .then(|| s.to_owned())
    };
    Some(Source {
        server: identifier(&data["server"])?,
        tool: identifier(&data["tool"])?,
    })
}

fn label(value: &Value) -> Option<String> {
    let name = value.as_str()?.trim_matches(' ');
    (!name.is_empty()
        && name.len() <= 96
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " _-()".contains(c)))
    .then(|| name.to_owned())
}

/// Entries cap opaque data at 4 KiB, while MCP results can be larger. Read complete
/// top-level fields, or complete leading members of a clipped `previews` array.
/// Never search for a descriptor inside arbitrary JSON or text.
fn result_fields(data: &ContentBytes) -> (Value, bool) {
    if data.omitted_bytes == 0 {
        return (
            serde_json::from_slice(&data.bytes).unwrap_or_default(),
            false,
        );
    }
    fn next<'a, T: Deserialize<'a>>(bytes: &mut &'a [u8]) -> Option<T> {
        let mut reader = serde_json::Deserializer::from_slice(bytes).into_iter::<T>();
        let item = reader.next()?.ok()?;
        *bytes = bytes[reader.byte_offset()..].trim_ascii_start();
        Some(item)
    }
    let mut fields = serde_json::Map::new();
    if let Some(mut rest) = data.bytes.trim_ascii_start().strip_prefix(b"{") {
        while let Some(key) = next::<String>(&mut rest) {
            let Some(value) = rest.strip_prefix(b":") else {
                break;
            };
            rest = value.trim_ascii_start();
            let Some(raw) = next::<&RawValue>(&mut rest) else {
                if key == "previews" {
                    let mut prefix = Vec::new();
                    if let Some(mut array) = rest.strip_prefix(b"[") {
                        for _ in 0..MAX_PER_CALL {
                            let Some(member) = next::<Value>(&mut array) else {
                                break;
                            };
                            if !array.is_empty() && !array.starts_with(b",") {
                                break;
                            }
                            prefix.push(member);
                            let Some(more) = array.strip_prefix(b",") else {
                                break;
                            };
                            array = more;
                        }
                    }
                    fields.insert(key, Value::Array(prefix));
                    return (Value::Object(fields), true);
                }
                break;
            };
            if matches!(
                key.as_str(),
                "preview"
                    | "previews"
                    | "label"
                    | "captured_at_ms"
                    | "omitted"
                    | "server"
                    | "tool"
                    | "structured_content"
            ) {
                fields.insert(key, serde_json::from_str(raw.get()).unwrap_or_default());
            }
            let Some(more) = rest.strip_prefix(b",") else {
                break;
            };
            rest = more.trim_ascii_start();
        }
    }
    (Value::Object(fields), false)
}

fn cache_root() -> Option<PathBuf> {
    let env = |name| {
        std::env::var_os(name)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(target_os = "macos") {
        env("HOME").map(|home| home.join("Library/Caches"))
    } else {
        env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|home| home.join(".cache")))
    }
}

/// Compatibility bridge to the pinned runtime's private preview cache. Open descendants
/// relative to held directory handles without following symlinks, verify ownership/modes,
/// and bind bytes to the descriptor before copying them into the conversation store.
fn load(root: &Path, preview: &Preview) -> Option<Vec<u8>> {
    if !lower_hex(&preview.sha256, 64)
        || preview.mime_type != "image/png"
        || !(1..=MAX_BYTES).contains(&preview.size_bytes)
        || !(1..=MAX_SIDE).contains(&preview.width)
        || !(1..=MAX_SIDE).contains(&preview.height)
    {
        return None;
    }
    let uid = rustix::process::geteuid().as_raw();
    let dir_flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY;
    // Platform roots may themselves be symlinks (for example, macOS /var).
    let root = File::from(open(root, dir_flags, Mode::empty()).ok()?);
    let dir_flags = dir_flags | OFlags::NOFOLLOW;
    let directory = |parent: &File, name: &str, private: bool| {
        let file = File::from(openat(parent, name, dir_flags, Mode::empty()).ok()?);
        let meta = file.metadata().ok()?;
        (meta.uid() == uid
            && meta.mode() & 0o022 == 0
            && (!private || meta.mode() & 0o777 == 0o700))
            .then_some(file)
    };
    let reagent = directory(&root, "reagent", false)?;
    let images = directory(&reagent, "images", true)?;
    let file = File::from(
        openat(
            &images,
            format!("{}.png", preview.sha256),
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .ok()?,
    );
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.uid() != uid
        || meta.mode() & 0o777 != 0o600
        || meta.len() != preview.size_bytes
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(preview.size_bytes + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != preview.size_bytes
        || format!("{:x}", Sha256::digest(&bytes)) != preview.sha256
    {
        return None;
    }
    validate_png(&bytes, preview)?;
    Some(bytes)
}

fn validate_png(bytes: &[u8], preview: &Preview) -> Option<()> {
    // The cache format is an encoder-produced, metadata-free static RGBA PNG. Do not
    // serve ancillary chunks or trailing bytes, even if the descriptor matches them.
    let mut chunks = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    loop {
        let (header, remaining) = chunks.split_at_checked(8)?;
        let size = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
        chunks = remaining.get(size.checked_add(4)?..)?;
        match &header[4..] {
            b"IHDR" | b"IDAT" => {}
            b"IEND" if size == 0 && chunks.is_empty() => break,
            _ => return None,
        }
    }
    let decoder =
        png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: 1024 * 1024 });
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.width != preview.width
        || info.height != preview.height
        || info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
        || info.interlaced
    {
        return None;
    }
    // Decode rows to check the compressed stream without allocating a full image.
    while reader.next_row().ok()?.is_some() {}
    reader.finish().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs::{self, DirBuilder, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::{symlink, DirBuilderExt, OpenOptionsExt, PermissionsExt};

    fn png(width: u32, rgba: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![rgba; width as usize * 4])
            .unwrap();
        bytes
    }

    fn publish(root: &Path, bytes: &[u8], width: u32) -> Value {
        let hash = format!("{:x}", Sha256::digest(bytes));
        let dir = root.join("reagent/images");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(format!("{hash}.png")))
            .unwrap()
            .write_all(bytes)
            .unwrap();
        json!({"sha256":hash,"mime_type":"image/png","width":width,"height":1,"size_bytes":bytes.len()})
    }

    fn observation(
        tool: &str,
        data: Value,
        success: bool,
        clip: bool,
    ) -> (Vec<Action>, EntryContent) {
        let field =
            |text: &[u8]| json!({"bytes":text,"original_bytes":text.len(),"omitted_bytes":0});
        let result = serde_json::to_vec(&data).unwrap();
        let data = if clip {
            assert!(result.len() > 4096);
            json!({"bytes":&result[..4096],"original_bytes":result.len(),"omitted_bytes":result.len()-4096})
        } else {
            field(&result)
        };
        let call = json!({"kind":"assistant","omitted_blocks":0,"native_bytes_omitted":0,
            "blocks":[{"kind":"tool_call","call_id":field(b"call"),"name":field(tool.as_bytes()),"arguments":field(b"{}")}]});
        let result = json!({"kind":"tool","call_id":field(b"call"),"name":field(tool.as_bytes()),"outcome":{
            "ok":success,"code":field(if success { b"ok" } else { b"mcp_tool_error" }),"message":field(b""),
            "data":data,"effect":field(b"applied"),"workspace":field(b""),"truncated":false,"effect_unknown":false}});
        let result = serde_json::from_value(result).unwrap();
        let mut actions = Vec::new();
        assert!(crate::activity::record(
            &mut actions,
            &serde_json::from_value(call).unwrap()
        ));
        assert!(crate::activity::record(&mut actions, &result));
        (actions, result)
    }

    #[test]
    fn replays_ordered_images_from_one_result_after_cache_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let red = png(2, 40);
        let blue = png(3, 200);
        let a = publish(root.path(), &red, 2);
        let b = publish(root.path(), &blue, 3);
        let data = json!({"server":"photos","tool":"show_image","previews":[
            {"preview":a,"label":"First (red)","captured_at_ms":1700000000000u64},
            {"preview":{"sha256":"https://example.test/not-a-preview.png"}},
            {"preview":b,"label":"/private/path","captured_at_ms":-1}], "text":["ignored".repeat(1000)]});
        let (mut actions, entry) = observation("mcp_call", data, true, true);
        let mut captures = Vec::new();
        project(&mut actions, &entry, &mut captures, |p| {
            load(root.path(), p)
        });
        let action = &actions[0];
        assert_eq!(action.call_id, "call");
        assert!(action.image_unavailable);
        assert_eq!(
            action.images.iter().map(|i| i.width).collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(action.images[0].label.as_deref(), Some("First (red)"));
        assert_eq!(action.images[0].captured_at_ms, Some(1700000000000));
        assert_eq!(action.images[1].label, None);
        assert_eq!(action.images[1].captured_at_ms, None);
        assert_eq!(captures[0].id, action.images[0].id);
        assert_eq!(captures[0].png, red);
        assert_eq!(captures[1].png, blue);
        let event = serde_json::to_string(action).unwrap();
        assert!(
            !event.contains("example.test")
                && !event.contains("ignored")
                && !event.contains("sha256")
        );
        assert!(
            !crate::activity::record(&mut actions, &entry),
            "replay doesn't settle a call again"
        );

        let db = root.path().join("chat.db");
        let mut store = crate::store::Store::open(&db).unwrap();
        store.create_chat("photos", "test", "", None, 1).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO messages (id, chat_id, role, text, status, created_at_ms)
            VALUES ('reply', 'photos', 'assistant', '', 'pending', 1)",
                [],
            )
            .unwrap();
        store
            .pending_activity("photos", "reply", &actions, &captures)
            .unwrap();
        let mut reply = store.message("reply").unwrap().unwrap();
        reply.status = "complete".into();
        store.finish_message(&reply, false).unwrap();
        drop(store);
        fs::remove_dir_all(root.path().join("reagent")).unwrap();
        let reopened = crate::store::Store::open(&db).unwrap();
        let reply = reopened.messages("photos").unwrap().pop().unwrap();
        assert_eq!(reply.activity, actions);
        let images = &reply.activity[0].images;
        assert_eq!(
            reopened.tool_image("photos", &images[0].id).unwrap(),
            Some(red)
        );
        assert_eq!(
            reopened.tool_image("photos", &images[1].id).unwrap(),
            Some(blue)
        );
    }

    #[test]
    fn clipped_preview_array_keeps_complete_members_and_reports_omission() {
        let root = tempfile::tempdir().unwrap();
        let first = publish(root.path(), &png(3, 0), 3);
        let second = publish(root.path(), &png(1, 100), 1);
        let data = json!({"previews":[first, second, {"label":"x".repeat(5000),"preview":first}]});
        let (mut actions, entry) = observation("mcp_call", data, true, true);
        let mut captures = Vec::new();
        project(&mut actions, &entry, &mut captures, |p| {
            load(root.path(), p)
        });
        let widths: Vec<_> = actions[0].images.iter().map(|i| i.width).collect();
        assert_eq!(widths, [3, 1]);
        assert!(actions[0].image_unavailable);
        assert_eq!(captures.len(), 2);
    }

    #[test]
    fn ordered_array_never_loads_more_than_the_per_call_limit() {
        let root = tempfile::tempdir().unwrap();
        let image = publish(root.path(), &png(1, 0), 1);
        let data = json!({"previews":vec![image; MAX_PER_CALL + 1]});
        let (mut actions, entry) = observation("mcp_call", data, true, false);
        let mut captures = Vec::new();
        let mut attempts = 0;
        project(&mut actions, &entry, &mut captures, |p| {
            attempts += 1;
            load(root.path(), p)
        });
        assert_eq!(attempts, MAX_PER_CALL);
        assert_eq!(captures.len(), MAX_PER_CALL);
        assert!(actions[0].image_unavailable);
    }

    #[test]
    fn only_accepted_top_level_runtime_previews_are_resolved() {
        let root = tempfile::tempdir().unwrap();
        let descriptor = publish(root.path(), &png(1, 0), 1);
        for (tool, success, data) in [
            ("read_file", true, json!({"preview":descriptor})),
            ("mcp_call", false, json!({"preview":descriptor})),
            (
                "mcp_call",
                true,
                json!({"structured_content":{"preview":descriptor},"text":["data:image/png;base64,foo"]}),
            ),
        ] {
            let (mut actions, entry) = observation(tool, data, success, false);
            project(&mut actions, &entry, &mut Vec::new(), |_| {
                panic!("must not resolve")
            });
            assert!(actions[0].images.is_empty());
        }
        let (mut actions, entry) =
            observation("view_image", json!({"preview":descriptor}), true, false);
        project(&mut actions, &entry, &mut Vec::new(), |p| {
            load(root.path(), p)
        });
        assert_eq!(actions[0].images.len(), 1);
        assert!(actions[0].image_source.is_none());
    }

    #[test]
    fn rejects_bad_cache_files_and_descriptor_limits() {
        let root = tempfile::tempdir().unwrap();
        let bytes = png(1, 0);
        let descriptor = publish(root.path(), &bytes, 1);
        let resolve = |value| load(root.path(), &serde_json::from_value(value).unwrap());
        assert_eq!(resolve(descriptor.clone()), Some(bytes.clone()));
        for (key, value) in [
            ("mime_type", json!("image/svg+xml")),
            ("width", json!(2)),
            ("height", json!(MAX_SIDE + 1)),
            ("size_bytes", json!(MAX_BYTES + 1)),
            ("sha256", json!("../elsewhere")),
        ] {
            let mut bad = descriptor.clone();
            bad[key] = value;
            assert!(resolve(bad).is_none(), "bad {key}");
        }
        assert!(resolve(publish(root.path(), b"<svg/>", 1)).is_none());
        let mut damage = bytes.clone();
        damage[45] ^= 1;
        assert!(resolve(publish(root.path(), &damage, 1)).is_none());
        let path = root
            .path()
            .join("reagent/images")
            .join(format!("{}.png", descriptor["sha256"].as_str().unwrap()));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(resolve(descriptor.clone()).is_none());
        fs::remove_file(&path).unwrap();
        assert!(resolve(descriptor.clone()).is_none());
        let outside = root.path().join("other.png");
        fs::write(&outside, bytes).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(outside, path).unwrap();
        assert!(resolve(descriptor).is_none());
    }
}
