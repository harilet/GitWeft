import { ACCENTS, DEFAULT_ACCENT, normalizeAccent } from "./settings";

export interface Workspace {
  id: string;
  name: string;
  color: string;
}

export interface WorkspaceState {
  activeId: string;
  list: Workspace[];
}

const KEY = "gitweft.workspaces";
export const DEFAULT_WORKSPACE_ID = "default";
export const MAX_WORKSPACES = 12;
export const MAX_WORKSPACE_NAME = 40;

/** Workspace colors reuse the accent palette so the app stays consistent. */
export const WORKSPACE_COLORS: string[] = ACCENTS.map((option) => option.value);

export function makeWorkspaceId(): string {
  if (typeof crypto !== "undefined" && "randomUUID" in crypto) {
    return crypto.randomUUID();
  }
  return `ws${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
}

export function normalizeWorkspaceName(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const name = value.trim().replace(/\s+/g, " ").slice(0, MAX_WORKSPACE_NAME);
  return name || null;
}

function defaultState(): WorkspaceState {
  return {
    activeId: DEFAULT_WORKSPACE_ID,
    list: [
      {
        id: DEFAULT_WORKSPACE_ID,
        name: "General",
        color: DEFAULT_ACCENT,
      },
    ],
  };
}

export function normalizeWorkspaceState(value: unknown): WorkspaceState {
  const raw = (value ?? {}) as Record<string, unknown>;
  const list: Workspace[] = [];
  const seen = new Set<string>();

  if (Array.isArray(raw.list)) {
    for (const item of raw.list) {
      if (!item || typeof item !== "object") continue;
      const entry = item as Record<string, unknown>;
      const name = normalizeWorkspaceName(entry.name);
      if (!name) continue;
      const id =
        typeof entry.id === "string" && entry.id.trim()
          ? entry.id.trim()
          : makeWorkspaceId();
      if (seen.has(id)) continue;
      seen.add(id);
      list.push({
        id,
        name,
        color:
          normalizeAccent(entry.color) ??
          WORKSPACE_COLORS[list.length % WORKSPACE_COLORS.length],
      });
      if (list.length >= MAX_WORKSPACES) break;
    }
  }

  if (!list.length) return defaultState();

  const activeId =
    typeof raw.activeId === "string" && seen.has(raw.activeId)
      ? raw.activeId
      : list[0].id;
  return { activeId, list };
}

export function loadWorkspaceState(): WorkspaceState {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return defaultState();
    return normalizeWorkspaceState(JSON.parse(raw));
  } catch {
    return defaultState();
  }
}

export function persistWorkspaceState(state: WorkspaceState): WorkspaceState {
  const normalized = normalizeWorkspaceState(state);
  try {
    localStorage.setItem(KEY, JSON.stringify(normalized));
  } catch {
    // ignore storage errors
  }
  return normalized;
}
