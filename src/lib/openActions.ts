export interface OpenAction {
  id: string;
  label: string;
  command: string;
  /** Run the command in the system default terminal instead of silently. */
  terminal: boolean;
}

const KEY = "gitweft.openActions";

export function makeOpenActionId(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) {
    return crypto.randomUUID();
  }
  return `oa${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
}

export function normalizeOpenAction(value: unknown): OpenAction | null {
  if (!value || typeof value !== "object") return null;
  const raw = value as Record<string, unknown>;
  const label = typeof raw.label === "string" ? raw.label.trim() : "";
  const command = typeof raw.command === "string" ? raw.command.trim() : "";
  if (!label || !command) return null;
  const id =
    typeof raw.id === "string" && raw.id.trim()
      ? raw.id.trim()
      : makeOpenActionId();
  return { id, label, command, terminal: raw.terminal === true };
}

export function loadOpenActions(): OpenAction[] {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .map(normalizeOpenAction)
      .filter((action): action is OpenAction => action !== null);
  } catch {
    return [];
  }
}

export function persistOpenActions(actions: OpenAction[]): OpenAction[] {
  const cleaned = actions
    .map(normalizeOpenAction)
    .filter((action): action is OpenAction => action !== null);
  try {
    localStorage.setItem(KEY, JSON.stringify(cleaned));
  } catch {
    // ignore storage errors
  }
  return cleaned;
}
