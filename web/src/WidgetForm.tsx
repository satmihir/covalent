import { useEffect, useId, useState, type RefObject } from "react";
import type { GenericWidget, ConfirmationValue } from "./confirmation";
import { widgetDefaults, widgetFields, widgetValue, type WidgetComponent, type WidgetValue } from "./widget";

type Props = {
  widget: GenericWidget;
  draftKey: string;
  drafts: Map<string, WidgetValue>;
  disabled: boolean;
  statusId: string;
  promptId: string;
  status: RefObject<HTMLParagraphElement | null>;
  onAnswer: (value: ConfirmationValue) => void;
};

/** Fixed native controls only. Model text never becomes markup, styles, links, or handlers. */
export function WidgetForm({ widget, draftKey, drafts, disabled, statusId, promptId, status, onAnswer }: Props) {
  const id = useId();
  // ConfirmationPanel keys this form by widget ID: resyncs must not overwrite edits.
  const [answers, setAnswers] = useState<WidgetValue>(() => drafts.get(draftKey) ?? widgetDefaults(widget.spec));
  const [error, setError] = useState(false);
  useEffect(() => {
    if (widget.state === "resolved") drafts.delete(draftKey);
  }, [widget.state, drafts, draftKey]);
  const fields = widgetFields(widget.spec);
  const direct = fields.length === 1 && fields[0].type === "buttons";
  const recorded = widget.response && typeof widget.response.value === "object" ? widget.response.value : null;
  const values = recorded ?? answers;
  const summary = widget.state === "stale" ? "Attempted answers" : widget.state !== "resolved" ? "Answer awaiting confirmation"
    : widget.response?.source === "voice" ? "Understood from voice" : "Submitted answers";
  const set = (field: string, value: string | string[]) => setAnswers((seen) => {
    const next = { ...seen, [field]: value };
    drafts.set(draftKey, next);
    return next;
  });
  const submit = (value: WidgetValue) => {
    if (disabled) return;
    if (!widgetValue(widget.spec, value)) { setError(true); return; }
    setError(false);
    status.current?.focus({ preventScroll: true });
    onAnswer(value);
  };
  function render(component: WidgetComponent, index: number) {
    const key = component.type === "group" || component.type === "text" ? index : component.id;
    if (component.type === "text") return <p className="widget-text" key={key}>{component.text}</p>;
    if (component.type === "group") return <fieldset className="widget-group" key={key}><legend>{component.label}</legend>{component.components.map(render)}</fieldset>;
    const inputId = `${id}-${component.id}`;
    if (component.type === "text_input") return <div className="widget-field" key={key}>
      <label htmlFor={inputId}>{component.label} <span className="widget-required">(required)</span></label>
      {component.default_value?.includes("\n") ? <textarea id={inputId} required maxLength={2048} disabled={disabled} rows={3}
        value={typeof values[component.id] === "string" ? values[component.id] as string : ""}
        onChange={(event) => set(component.id, event.target.value)} />
        : <input id={inputId} type="text" required maxLength={2048} disabled={disabled} value={typeof values[component.id] === "string" ? values[component.id] as string : ""}
          onChange={(event) => set(component.id, event.target.value)} />}
    </div>;
    return <fieldset className="widget-field" key={key}>
      <legend>{component.label} <span className="widget-required">(required)</span></legend>
      <div className={component.type === "buttons" ? "widget-buttons" : "widget-options"}>
        {component.options.map((option) => {
          const value = values[component.id];
          const selected = Array.isArray(value) ? value.includes(option.value) : value === option.value;
          if (component.type === "buttons") return <button type="button" key={option.value} aria-pressed={selected} disabled={disabled}
            onClick={() => { set(component.id, option.value); if (direct) submit({ [component.id]: option.value }); }}>{option.label}</button>;
          return <label className="widget-option" key={option.value}>
            <input type={component.type === "multi_choice" ? "checkbox" : "radio"} name={inputId} checked={selected} disabled={disabled}
              required={component.type === "single_choice"} onChange={(event) => {
                if (component.type === "multi_choice") {
                  const selections = Array.isArray(value) ? value : [];
                  // Canonical option order is stable regardless of click order.
                  set(component.id, component.options.filter((item) => item.value === option.value ? event.target.checked : selections.includes(item.value)).map((item) => item.value));
                } else set(component.id, option.value);
              }} />
            <span>{option.label}</span>
          </label>;
        })}
      </div>
      {component.type === "multi_choice" && <div className="widget-buttons">
        <button type="button" aria-pressed={Array.isArray(values[component.id]) && values[component.id].length === 0}
          disabled={disabled} onClick={() => set(component.id, [])}>None</button>
      </div>}
    </fieldset>;
  }
  return <form className="widget-form" aria-labelledby={promptId} aria-describedby={statusId} onSubmit={(event) => { event.preventDefault(); submit(answers); }}>
    {widget.spec.components.map(render)}
    {recorded && <section className="widget-answer" aria-label={summary}>
      <p className="widget-answer-title">{summary}</p>
      <dl>{fields.map((field) => {
        const value = recorded[field.id];
        const display = field.type === "text_input" ? value
          : field.type === "multi_choice" ? (field.options.filter((option) => Array.isArray(value) && value.includes(option.value)).map((option) => option.label).join(", ") || "None")
          : field.options.find((option) => option.value === value)?.label;
        return <div key={field.id}><dt>{field.label}</dt><dd>{display}</dd></div>;
      })}</dl>
    </section>}
    {widget.state === "pending" && fields.length > 1 && <p className="widget-text confirmation-status">For a text reply, use {fields.map((field) => `${field.id}: answer`).join("; ")}.</p>}
    {!direct && <button type="submit" disabled={disabled}>Submit answers</button>}
    {error && !recorded && <p className="confirmation-error" role="alert">Complete every field with a valid answer before submitting.</p>}
  </form>;
}
