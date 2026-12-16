export type WidgetOption = { value: string; label: string };
export type WidgetField =
  | { type: "buttons" | "single_choice" | "multi_choice"; id: string; label: string; options: WidgetOption[] }
  | { type: "text_input"; id: string; label: string };
export type WidgetComponent = WidgetField | { type: "text"; text: string } | { type: "group"; label: string; components: WidgetComponent[] };
export type WidgetSpec = { spoken: string; components: WidgetComponent[] };
export type WidgetValue = Record<string, string | string[]>;

const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const keys = (value: Record<string, unknown>, expected: string[]) => Object.keys(value).length === expected.length && expected.every((key) => Object.hasOwn(value, key));
const trim = (text: string) => text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
const bytes = (text: string) => new TextEncoder().encode(text).length;
const safeText = (value: unknown, limit: number): value is string => typeof value === "string" && value.length <= limit && !!trim(value) && bytes(value) <= limit && !/[\x00-\x08\x0b-\x1f\x7f-\x9f\ud800-\udfff]/u.test(value);
const identifier = (value: unknown): value is string => typeof value === "string" && /^[a-z][a-z0-9_-]{0,31}$/.test(value);

/** Bound work before serialization or recursive decoding, even for hostile/deep network data. */
function bounded(value: unknown): boolean {
  const stack: { value: unknown; depth: number }[] = [{ value, depth: 0 }];
  const seen = new Set<object>();
  let count = 0;
  while (stack.length) {
    const { value: item, depth } = stack.pop()!;
    if (++count > 1024 || depth > 12) return false;
    if (typeof item === "string" && item.length > 4096) return false;
    if (item && typeof item === "object") {
      if (seen.has(item)) return false;
      seen.add(item);
      const children = Array.isArray(item) ? item : Object.values(item);
      if (children.length > 64) return false;
      for (const child of children) stack.push({ value: child, depth: depth + 1 });
    } else if (item !== null && !["string", "number", "boolean"].includes(typeof item)) return false;
  }
  return true;
}

/** This allowlist is deliberately the same small, inert DSL accepted by show_widget. */
export function widgetSpec(value: unknown): WidgetSpec | null {
  if (!bounded(value) || !object(value) || !keys(value, ["spoken", "components"]) || !safeText(value.spoken, 2048)) return null;
  if (bytes(JSON.stringify(value)) > 4096) return null;
  let nodes = 0;
  let fields = 0;
  const ids = new Set<string>();
  function components(value: unknown, depth: number): boolean {
    if (!Array.isArray(value) || value.length < 1 || value.length > 32) return false;
    return value.every((component) => {
      if (++nodes > 32 || !object(component)) return false;
      if (component.type === "text") return keys(component, ["type", "text"]) && safeText(component.text, 1024);
      if (component.type === "group") return depth < 3 && keys(component, ["type", "label", "components"]) && safeText(component.label, 256) && components(component.components, depth + 1);
      if (!["buttons", "single_choice", "multi_choice", "text_input"].includes(component.type as string) ||
          !identifier(component.id) || ids.has(component.id) || !safeText(component.label, 256) || ++fields > 12) return false;
      ids.add(component.id);
      if (component.type === "text_input") return keys(component, ["type", "id", "label"]);
      if (!keys(component, ["type", "id", "label", "options"]) || !Array.isArray(component.options) || component.options.length < 2 || component.options.length > 8) return false;
      const values = new Set<string>();
      const labels = new Set<string>();
      return component.options.every((option) => {
        if (!object(option) || !keys(option, ["value", "label"]) || !identifier(option.value) || !safeText(option.label, 256)) return false;
        const label = trim(option.label).toLowerCase();
        if (values.has(option.value) || labels.has(label) || (component.type === "multi_choice" && (option.value === "none" || /^none[.!?]?$/.test(label)))) return false;
        values.add(option.value);
        labels.add(label);
        return true;
      });
    });
  }
  if (!components(value.components, 0) || fields === 0) return null;
  const spec = value as WidgetSpec;
  return bytes(JSON.stringify({ type: "widget", version: 1, fallback_text: widgetFallback(spec) })) <= 4096 ? spec : null;
}

export function widgetFields(spec: WidgetSpec): WidgetField[] {
  return spec.components.flatMap(function flatten(component): WidgetField[] {
    return component.type === "group" ? component.components.flatMap(flatten) : component.type === "text" ? [] : [component];
  });
}

/** No partial answers, unknown fields, duplicate selections, or oversized input values. */
export function widgetValue(spec: WidgetSpec, value: unknown): value is WidgetValue {
  if (!object(value)) return false;
  const fields = widgetFields(spec);
  if (!keys(value, fields.map((field) => field.id))) return false;
  return fields.every((field) => {
    const answer = value[field.id];
    if (field.type === "text_input") return safeText(answer, 2048);
    if (field.type === "multi_choice") return Array.isArray(answer) && answer.length <= field.options.length &&
      answer.every((choice) => typeof choice === "string" && field.options.some((option) => option.value === choice)) && new Set(answer).size === answer.length;
    return typeof answer === "string" && field.options.some((option) => option.value === answer);
  }) && bytes(JSON.stringify(value)) <= 16384;
}

const folded = (text: string) => trim(text).toLowerCase();
function fieldAnswer(field: WidgetField, text: string): string | string[] | null {
  if (field.type === "text_input") return safeText(text, 2048) ? trim(text) : null;
  text = trim(text);
  if (!text) return null;
  const choice = (text: string, terminal: boolean) => {
    text = trim(text);
    const exact = (answer: string): string | null | undefined => {
      // Explicit IDs remain speakable even when another option's label aliases that ID.
      const byValue = field.options.find((option) => option.value === answer.replace(/[A-Z]/g, (letter) => letter.toLowerCase()));
      if (byValue) return byValue.value;
      const labels = field.options.filter((option) => folded(option.label) === answer.toLowerCase());
      return labels.length > 1 ? null : labels[0]?.value;
    };
    const value = exact(text);
    // Never discard an exact label's meaningful punctuation, or rescue an ambiguous label.
    if (value !== undefined) return value;
    return terminal && /[.!?]$/.test(text) ? exact(text.slice(0, -1)) ?? null : null;
  };
  if (field.type !== "multi_choice") return choice(text, true);
  if (/^none[.!?]?$/i.test(text)) return [];
  const parts = text.split(",");
  const answers = parts.map((part, index) => choice(part, index === parts.length - 1));
  return answers.every((answer) => answer !== null) && new Set(answers).size === answers.length
    ? field.options.filter((option) => answers.includes(option.value)).map((option) => option.value) : null;
}

/** Exact, complete speech/text grammar; ambiguity remains an ordinary conversation message. */
export function normalizeWidget(spec: WidgetSpec, text: string): WidgetValue | null {
  if (/[\x00-\x08\x0b-\x1f\x7f-\x9f\ud800-\udfff]/u.test(text)) return null;
  const fields = widgetFields(spec);
  const answer: WidgetValue = {};
  if (fields.length === 1) {
    const value = fieldAnswer(fields[0], text);
    if (value === null) return null;
    answer[fields[0].id] = value;
  } else {
    const parts = text.split(";");
    if (parts.length !== fields.length) return null;
    for (const part of parts) {
      const colon = part.indexOf(":");
      if (colon < 0) return null;
      const name = folded(part.slice(0, colon));
      const byId = fields.find((field) => field.id === name);
      const matches = byId ? [byId] : fields.filter((field) => folded(field.label) === name);
      if (matches.length !== 1 || Object.hasOwn(answer, matches[0].id)) return null;
      const value = fieldAnswer(matches[0], part.slice(colon + 1));
      if (value === null) return null;
      answer[matches[0].id] = value;
    }
  }
  return widgetValue(spec, answer) ? answer : null;
}

/** Key order is not semantic; option/selection/component order is. Inputs are already bounded. */
export function equalWidgetData(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((value, index) => equalWidgetData(value, b[index]));
  return object(a) && object(b) && Object.keys(a).length === Object.keys(b).length && Object.keys(a).every((key) => Object.hasOwn(b, key) && equalWidgetData(a[key], b[key]));
}

/** Canonical accessible speech fallback, also used to mirror the server's result-byte limit. */
export function widgetFallback(spec: WidgetSpec): string {
  let output = `${spec.spoken}\n\n`;
  function append(components: WidgetComponent[]) {
    for (const component of components) {
      if (component.type === "text") output += `${component.text}\n`;
      else if (component.type === "group") { output += `${component.label}:\n`; append(component.components); }
      else {
        output += `${component.label} (${component.id}): `;
        if (component.type === "text_input") output += "Enter or say your answer.";
        else output += component.options.map((option) => `${option.label} (${option.value})`).join("; ") +
          (component.type === "multi_choice" ? ". Select any; separate spoken choices with commas, or say none." : ". Choose one label or value.");
        output += "\n";
      }
    }
  }
  append(spec.components);
  return output + (widgetFields(spec).length === 1 ? "Reply with your answer. All fields are required." :
    "Answer every field as field_id: answer; field_id: answer. Use the field IDs shown in parentheses. All fields are required.");
}
