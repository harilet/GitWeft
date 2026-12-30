import { DEFAULT_WORKSPACE_ID } from "./workspaces";

export interface RecentProject {
  path: string;
  name: string;
  pinned: boolean;
  lastOpened: number;
  /** Workspace the project belongs to; projects live in exactly one. */
  workspaceId: string;
}

const KEY = "gitweft.recents";
const LEGACY_KEY = "gitman.recents";
const MAX = 30;

export function loadRecents(): RecentProject[] {
  try {
    const raw = localStorage.getItem(KEY) ?? localStorage.getItem(LEGACY_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (p): p is Record<string, unknown> =>
          !!p && typeof p === "object" && typeof p.path === "string",
      )
      .map((p) => ({
        path: p.path as string,
        name: typeof p.name === "string" ? p.name : (p.path as string),
        pinned: p.pinned === true,
        lastOpened: typeof p.lastOpened === "number" ? p.lastOpened : 0,
        workspaceId:
          typeof p.workspaceId === "string" && p.workspaceId
            ? p.workspaceId
            : DEFAULT_WORKSPACE_ID,
      }));
  } catch {
    return [];
  }
}

export function sortRecents(list: RecentProject[]): RecentProject[] {
  return [...list].sort((a, b) => {
    if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
    return b.lastOpened - a.lastOpened;
  });
}

export function persistRecents(list: RecentProject[]) {
  try {
    localStorage.setItem(KEY, JSON.stringify(list.slice(0, MAX)));
  } catch {
    // ignore storage errors
  }
}
