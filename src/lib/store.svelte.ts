import { listen } from "@tauri-apps/api/event";
import type { ConflictChoice, RowPick } from "./conflicts";
import {
  git,
  type BranchGraph,
  type BranchInfo,
  type CommitInfo,
  type ConflictFile,
  type FileStatus,
  type MergePreview,
  type RemoteInfo,
  type RepoInfo,
  type Snapshot,
  type StashInfo,
  type TagInfo,
  type UserConfig,
} from "./api";
import {
  loadRecents,
  persistRecents,
  sortRecents,
  type RecentProject,
} from "./recents";
import {
  loadOpenActions,
  persistOpenActions,
  type OpenAction,
} from "./openActions";
import {
  DEFAULT_WORKSPACE_ID,
  MAX_WORKSPACES,
  WORKSPACE_COLORS,
  loadWorkspaceState,
  makeWorkspaceId,
  normalizeWorkspaceName,
  persistWorkspaceState,
  type Workspace,
  type WorkspaceState,
} from "./workspaces";
import {
  createError,
  friendlyError,
  loadErrors,
  persistErrors,
  errorDetail,
  type ErrorLogEntry,
} from "./errorlog";
import {
  COMMIT_PROMPT,
  isAiConfigured,
  loadAiSettings,
  normalizeCommitMessage,
  persistAiSettings,
  resolveAiConfig,
  runAiAgent,
  type AiConfig,
  type AiMessage,
  type AiSettings,
  type AiToolCall,
} from "./ai";

export type ViewKey = "changes" | "history" | "branches" | "tags" | "stashes";
export type SettingsTab =
  | "appearance"
  | "workspaces"
  | "identity"
  | "open"
  | "ai"
  | "errors"
  | "keys";
export type AiMode = "chat" | "commit";

export interface AiEntry {
  id: number;
  role: "user" | "assistant" | "tool";
  content: string;
  toolName?: string;
  toolArguments?: string;
  toolResult?: string;
  toolState?: "running" | "done" | "error";
}

export interface DiffTarget {
  title: string;
  subtitle: string;
  patch: string;
  path?: string;
  staged?: boolean;
}

export interface ConfirmOptions {
  title: string;
  message?: string;
  details?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  extra?: { label: string };
  danger?: boolean;
}

interface ConfirmRequest extends ConfirmOptions {
  resolve: (value: boolean | null) => void;
}

/** Saved conflict-resolver state, kept per conflicted file path. */
export interface ConflictDraft {
  path: string;
  content: string;
  choices: Record<number, ConflictChoice>;
  /** Blocks the user explicitly chose a side for. */
  decided: number[];
  /** Blocks currently collapsed behind their header. */
  collapsed: number[];
  manual: boolean;
  manualText?: string;
  showFullFile: boolean;
  /** Per-block custom result text (line picks or a manual block edit). */
  customs: Record<number, string>;
  /** Aligned-row picks backing `customs`. */
  picks: Record<number, Record<number, RowPick>>;
  /** Blocks currently showing the line-pick view. */
  pickViews: number[];
}

let sessionCounter = 0;

const LOG_PAGE = 300;
const AUTO_FETCH_INTERVAL = 5 * 60 * 1000;
const AUTO_REFRESH_INTERVAL = 30 * 1000;
const LAST_FETCH_KEY = "gitweft.lastFetch";

function lastFetchedAt(path: string): number {
  try {
    const raw = localStorage.getItem(LAST_FETCH_KEY);
    if (!raw) return 0;
    const map = JSON.parse(raw);
    return typeof map?.[path] === "number" ? map[path] : 0;
  } catch {
    return 0;
  }
}

function markFetched(path: string) {
  try {
    const raw = localStorage.getItem(LAST_FETCH_KEY);
    const map = raw ? JSON.parse(raw) : {};
    map[path] = Date.now();
    localStorage.setItem(LAST_FETCH_KEY, JSON.stringify(map));
  } catch {
    // ignore storage errors
  }
}

/**
 * Rebuild the visible conversation from the provider history. Tool calls live
 * alongside normal messages there, so this guarantees tool rows survive even if
 * a live progress callback was missed.
 */
function buildAiEntries(
  history: AiMessage[],
  nextId: () => number,
): AiEntry[] {
  const entries: AiEntry[] = [];
  const pending: number[] = [];

  const pushTool = (call: NonNullable<AiMessage["toolCalls"]>[number]) => {
    entries.push({
      id: nextId(),
      role: "tool",
      content: call.name,
      toolName: call.name,
      toolArguments: call.arguments,
      toolResult: "",
      toolState: "done",
    });
    pending.push(entries.length - 1);
  };

  for (const message of history) {
    if (message.role === "user") {
      entries.push({ id: nextId(), role: "user", content: message.content });
    } else if (message.role === "assistant") {
      const calls = message.toolCalls ?? [];
      if (calls.length > 0) {
        if (message.content.trim()) {
          entries.push({
            id: nextId(),
            role: "assistant",
            content: message.content,
          });
        }
        for (const call of calls) pushTool(call);
      } else if (message.content.trim()) {
        entries.push({
          id: nextId(),
          role: "assistant",
          content: message.content,
        });
      }
    } else if (message.role === "tool" && pending.length > 0) {
      const match = pending.findIndex(
        (index) => entries[index].toolName === message.toolName,
      );
      const entryIndex = pending.splice(match >= 0 ? match : 0, 1)[0];
      entries[entryIndex] = {
        ...entries[entryIndex],
        toolResult: message.content,
        toolState: message.content.startsWith("Error:") ? "error" : "done",
      };
    }
  }

  return entries;
}

/**
 * A single open repository. Every backend call is scoped to this repository's
 * path, so multiple sessions can be open (and acted upon) independently.
 */
export class RepoSession {
  readonly id: string;
  private app: AppStore;

  readonly path: string;
  /** Workspace this session belongs to; projects live in exactly one. */
  workspaceId = $state(DEFAULT_WORKSPACE_ID);
  repo = $state<RepoInfo | null>(null);
  status = $state<FileStatus[]>([]);
  log = $state<CommitInfo[]>([]);
  logHasMore = $state(false);
  branches = $state<BranchInfo[]>([]);
  graph = $state<BranchGraph | null>(null);
  graphIncludeRemote = $state(false);
  remotes = $state<RemoteInfo[]>([]);
  tags = $state<TagInfo[]>([]);
  stashes = $state<StashInfo[]>([]);
  user = $state<UserConfig | null>(null);

  view = $state<ViewKey>("changes");
  diff = $state<DiffTarget | null>(null);
  selectedCommit = $state<CommitInfo | null>(null);

  conflict = $state<ConflictFile | null>(null);
  conflictLoading = $state(false);
  conflictDrafts = $state<Record<string, ConflictDraft>>({});

  commitMessage = $state("");

  aiOpen = $state(false);
  aiMode = $state<AiMode>("chat");
  aiEntries = $state<AiEntry[]>([]);
  aiDraft = $state("");
  aiRunning = $state(false);
  aiStatus = $state<string | null>(null);
  private aiHistory: AiMessage[] = [];
  private aiEntrySeq = 0;

  busy = $state(false);

  private autoRefreshing = false;
  private autoRefreshFailed = false;

  constructor(
    app: AppStore,
    info: RepoInfo,
    workspaceId = DEFAULT_WORKSPACE_ID,
  ) {
    this.app = app;
    this.id = `s${++sessionCounter}`;
    this.path = info.path;
    this.workspaceId = workspaceId;
    this.repo = info;
  }

  get staged(): FileStatus[] {
    return this.status.filter((f) => f.staged);
  }

  get unstaged(): FileStatus[] {
    return this.status.filter((f) => f.unstaged);
  }

  get conflicts(): FileStatus[] {
    return this.status.filter((f) => f.index === "U" || f.worktree === "U");
  }

  get localBranches(): BranchInfo[] {
    return this.branches.filter((b) => !b.isRemote);
  }

  get remoteBranches(): BranchInfo[] {
    return this.branches.filter((b) => b.isRemote);
  }

  private async run<T>(fn: () => Promise<T>, successMsg?: string): Promise<T | null> {
    this.busy = true;
    try {
      const result = await fn();
      if (successMsg) this.app.notify(successMsg, "success");
      return result;
    } catch (e) {
      this.app.notifyError(e);
      return null;
    } finally {
      this.busy = false;
      this.app.progress = null;
    }
  }

  private async runVoid(fn: () => Promise<void>, successMsg?: string): Promise<boolean> {
    this.busy = true;
    try {
      await fn();
      if (successMsg) this.app.notify(successMsg, "success");
      return true;
    } catch (e) {
      this.app.notifyError(e);
      return false;
    } finally {
      this.busy = false;
      this.app.progress = null;
    }
  }

  async refreshAll() {
    if (!this.repo) return;
    this.busy = true;
    try {
      this.applySnapshot(
        await git.getSnapshot(this.path, LOG_PAGE, this.graphIncludeRemote),
      );
    } catch (e) {
      this.app.notifyError(e);
    } finally {
      this.busy = false;
    }
  }

  private applySnapshot(s: Snapshot) {
    this.status = s.status;
    this.log = s.log;
    this.logHasMore = s.log.length >= LOG_PAGE;
    this.branches = s.branches;
    this.graph = s.graph;
    this.remotes = s.remotes;
    this.tags = s.tags;
    this.stashes = s.stashes;
    this.user = s.user;
    this.repo = s.repo;

    if (this.diff?.path) {
      const path = this.diff.path;
      const staged = this.diff.staged;
      const file = this.status.find((f) => f.path === path);
      if (staged ? !file?.staged : !file?.unstaged) this.diff = null;
    }
    if (this.conflict) {
      const path = this.conflict.path;
      if (!this.conflicts.some((f) => f.path === path)) this.conflict = null;
    }
    const stillConflicted = new Set(this.conflicts.map((f) => f.path));
    const drafts = { ...this.conflictDrafts };
    let pruned = false;
    for (const draftPath of Object.keys(drafts)) {
      if (!stillConflicted.has(draftPath)) {
        delete drafts[draftPath];
        pruned = true;
      }
    }
    if (pruned) this.conflictDrafts = drafts;
  }

  /**
   * Prune stale remote-tracking branches in the background when a project is
   * opened. Throttled and silent: failures (offline, auth, missing remote) are
   * ignored so opening a repository never blocks or reports an error.
   */
  async autoFetch() {
    if (!this.repo || this.remotes.length === 0) return;
    if (Date.now() - lastFetchedAt(this.path) < AUTO_FETCH_INTERVAL) return;
    try {
      await git.fetch(this.path, null);
      markFetched(this.path);
      await Promise.all([this.refreshBranches(), this.refreshGraph()]);
    } catch {
      // Background sync: ignore errors.
    } finally {
      this.app.progress = null;
    }
  }

  async autoRefresh() {
    if (!this.repo || this.busy || this.autoRefreshing) return;
    if (this.app.progress !== null) return;
    this.autoRefreshing = true;
    try {
      this.applySnapshot(
        await git.getSnapshot(this.path, LOG_PAGE, this.graphIncludeRemote),
      );
      this.autoRefreshFailed = false;
    } catch (e) {
      if (!this.autoRefreshFailed) {
        this.app.logError(typeof e === "string" ? e : String(e));
        this.autoRefreshFailed = true;
      }
    } finally {
      this.autoRefreshing = false;
    }
  }

  async refreshStatus() {
    if (!this.repo) return;
    this.status = await git.getStatus(this.path);
  }

  async refreshLog() {
    if (!this.repo) return;
    this.log = await git.getLog(this.path, LOG_PAGE);
    this.logHasMore = this.log.length >= LOG_PAGE;
  }

  async loadMoreLog() {
    if (!this.repo) return;
    const next = await this.run(() =>
      git.getLog(this.path, LOG_PAGE, this.log.length),
    );
    if (next !== null) {
      this.log = [...this.log, ...next];
      this.logHasMore = next.length >= LOG_PAGE;
    }
  }

  async refreshBranches() {
    if (!this.repo) return;
    this.branches = await git.listBranches(this.path);
  }

  async refreshGraph() {
    if (!this.repo) return;
    this.graph = await git.getBranchGraph(this.path, this.graphIncludeRemote);
  }

  async setGraphRemote(includeRemote: boolean) {
    this.graphIncludeRemote = includeRemote;
    await this.refreshGraph();
  }

  async refreshRemotes() {
    if (!this.repo) return;
    this.remotes = await git.listRemotes(this.path);
  }

  async refreshTags() {
    if (!this.repo) return;
    this.tags = await git.listTags(this.path);
  }

  async refreshStashes() {
    if (!this.repo) return;
    this.stashes = await git.listStashes(this.path);
  }

  async openTerminal() {
    return this.runVoid(() => git.openTerminal(this.path));
  }

  async openFileManager() {
    return this.runVoid(() => git.openFileManager(this.path));
  }

  async runOpenAction(command: string, terminal = false) {
    return this.runVoid(() => git.runOpenAction(this.path, command, terminal));
  }

  async saveUserConfig(name: string, email: string, global: boolean) {
    const ok = await this.runVoid(
      () => git.setUserConfig(this.path, name, email, global),
      "Git identity saved",
    );
    if (ok) {
      this.user = await git
        .getUserConfig(this.path)
        .catch(() => this.user);
    }
    return ok;
  }

  async loadWorkingDiff(path: string, staged: boolean) {
    const patch = await this.run(() =>
      git.getWorktreeDiff(this.path, path, staged),
    );
    if (patch !== null) {
      this.diff = {
        title: path,
        subtitle: staged ? "Staged changes" : "Working tree changes",
        patch,
        path,
        staged,
      };
    }
  }

  async openConflict(path: string) {
    this.conflictLoading = true;
    try {
      this.conflict = await git.getConflict(this.path, path);
    } catch (e) {
      this.app.notifyError(e);
    } finally {
      this.conflictLoading = false;
    }
  }

  closeConflict() {
    this.conflict = null;
  }

  saveConflictDraft(draft: ConflictDraft) {
    this.conflictDrafts = { ...this.conflictDrafts, [draft.path]: draft };
  }

  discardConflictDraft(path: string) {
    const next = { ...this.conflictDrafts };
    delete next[path];
    this.conflictDrafts = next;
  }

  async resolveConflict(
    path: string,
    side: "ours" | "theirs" | "base" | null,
    content: string | null,
  ) {
    const ok = await this.runVoid(() =>
      git.resolveConflict(this.path, path, side, content),
    );
    if (!ok) return false;

    this.conflict = null;
    this.discardConflictDraft(path);
    await this.refreshAll();
    const remaining = this.conflicts.length;
    this.app.notify(
      remaining === 0
        ? "All conflicts resolved — commit to finish the merge"
        : `Conflict resolved · ${remaining} remaining`,
      "success",
    );
    return true;
  }

  async abortMerge() {
    const ok = await this.runVoid(
      () => git.abortMerge(this.path),
      "Merge aborted",
    );
    if (ok) {
      this.conflict = null;
      await this.refreshAll();
    }
    return ok;
  }

  async loadCommit(commit: CommitInfo) {
    this.selectedCommit = commit;
    const patch = await this.run(() =>
      git.getCommitDiff(this.path, commit.oid),
    );
    if (patch !== null) {
      this.diff = {
        title: commit.summary || commit.short,
        subtitle: `${commit.short} · ${commit.author}`,
        patch,
      };
    }
  }

  openAi(mode: AiMode = "chat") {
    if (resolveAiConfig(this.app.aiSettings, this.path).disabled) return;
    if (mode === "commit" && !this.aiRunning) {
      this.aiEntries = [];
      this.aiHistory = [];
      this.aiDraft = COMMIT_PROMPT;
    }
    this.aiOpen = true;
    this.aiMode = mode;
    this.aiStatus = null;
    if (mode === "commit" && !this.aiDraft.trim()) {
      this.aiDraft = COMMIT_PROMPT;
    }
  }

  closeAi() {
    this.aiOpen = false;
    this.aiStatus = null;
  }

  resetAi() {
    if (this.aiRunning) return;
    this.aiEntries = [];
    this.aiHistory = [];
    this.aiDraft = "";
    this.aiStatus = null;
  }

  async sendAi() {
    const prompt = this.aiDraft.trim();
    if (!prompt || this.aiRunning) return;

    const config = this.app.aiConfig;
    if (config.disabled) {
      this.app.notify("The AI assistant is disabled for this repository", "error");
      return;
    }
    if (!isAiConfigured(config)) {
      this.app.notify("Configure an AI provider in Settings → AI", "error");
      this.app.openAiSettings();
      return;
    }

    this.aiDraft = "";
    this.aiRunning = true;
    this.aiStatus = "Thinking…";
    this.aiEntries = [
      ...this.aiEntries,
      { id: ++this.aiEntrySeq, role: "user", content: prompt },
    ];

    const history: AiMessage[] = [
      ...this.aiHistory,
      { role: "user", content: prompt },
    ];
    const toolEntries = new Map<AiToolCall, number>();
    try {
      const result = await runAiAgent(
        config,
        this.path,
        history,
        (status) => {
          this.aiStatus = status;
        },
        (event) => {
          if (event.phase === "start") {
            const id = ++this.aiEntrySeq;
            toolEntries.set(event.call, id);
            this.aiEntries = [
              ...this.aiEntries,
              {
                id,
                role: "tool",
                content: event.call.name,
                toolName: event.call.name,
                toolArguments: event.call.arguments,
                toolState: "running",
              },
            ];
            return;
          }
          const id = toolEntries.get(event.call);
          if (id === undefined) return;
          const state = event.phase === "error" ? "error" : "done";
          this.aiEntries = this.aiEntries.map((entry) =>
            entry.id === id
              ? {
                  ...entry,
                  toolState: state,
                  toolResult: event.result ?? "",
                }
              : entry,
          );
        },
      );
      this.aiHistory = result.history;
      const rebuilt = buildAiEntries(
        result.history,
        () => ++this.aiEntrySeq,
      );
      this.aiEntries = result.text
        ? rebuilt
        : [
            ...rebuilt,
            {
              id: ++this.aiEntrySeq,
              role: "assistant",
              content: "The model returned an empty response.",
            },
          ];
    } catch (e) {
      const text = errorDetail(e);
      this.app.notifyError(e);
      this.aiEntries = [
        ...this.aiEntries,
        { id: ++this.aiEntrySeq, role: "assistant", content: `⚠ ${text}` },
      ];
    } finally {
      this.aiRunning = false;
      this.aiStatus = null;
    }
  }

  useAiCommitMessage(text: string) {
    const message = normalizeCommitMessage(text);
    if (!message) return;
    this.commitMessage = message;
    this.aiOpen = false;
    this.app.notify("Commit message inserted", "success");
  }

  async stage(path: string) {
    await this.run(() => git.stageFile(this.path, path));
    await this.refreshStatus();
  }

  async unstage(path: string) {
    await this.run(() => git.unstageFile(this.path, path));
    await this.refreshStatus();
  }

  async stageAll() {
    await this.run(() => git.stageAll(this.path));
    await this.refreshStatus();
  }

  async unstageAll() {
    await this.run(() => git.unstageAll(this.path));
    await this.refreshStatus();
  }

  async discard(path: string) {
    await this.run(
      () => git.discardFile(this.path, path),
      `Discarded changes in ${path}`,
    );
    await this.refreshStatus();
  }

  async commit(message: string, name?: string, email?: string) {
    const oid = await this.run(
      () => git.commit(this.path, message, name, email),
      "Commit created",
    );
    if (oid) {
      this.commitMessage = "";
      await this.refreshAll();
      return true;
    }
    return false;
  }

  async createBranch(name: string, checkout: boolean) {
    const ok = await this.runVoid(
      () => git.createBranch(this.path, name, checkout),
      `Branch ${name} created`,
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async deleteBranch(name: string, force: boolean) {
    const ok = await this.runVoid(
      () => git.deleteBranch(this.path, name, force),
      `Branch ${name} deleted`,
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async checkout(name: string) {
    const ok = await this.runVoid(
      () => git.checkoutBranch(this.path, name),
      `Switched to ${name}`,
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async merge(name: string) {
    const res = await this.run(() => git.mergeBranch(this.path, name));
    await this.refreshAll();
    if (this.conflicts.length > 0) {
      this.view = "changes";
      this.diff = null;
    }
    if (res !== null) {
      this.app.notify(res || `Merged ${name}`, "success");
    }
    return res !== null;
  }

  async mergePreview(name: string): Promise<MergePreview | null> {
    return this.run(() => git.getMergePreview(this.path, name));
  }

  async addRemote(name: string, url: string) {
    const ok = await this.runVoid(
      () => git.addRemote(this.path, name, url),
      `Remote ${name} added`,
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async removeRemote(name: string) {
    const ok = await this.runVoid(
      () => git.removeRemote(this.path, name),
      `Remote ${name} removed`,
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async fetch(remote: string | null) {
    const res = await this.run(() => git.fetch(this.path, remote));
    if (res !== null) {
      markFetched(this.path);
      this.app.notify(res || "Fetch complete", "success");
      await this.refreshAll();
    }
  }

  async pull(remote: string | null, branch: string | null = null) {
    const res = await this.run(() => git.pull(this.path, remote, branch));
    if (res !== null) {
      markFetched(this.path);
      this.app.notify(res || "Pull complete", "success");
    }
    await this.refreshAll();
    if (this.conflicts.length > 0) {
      this.view = "changes";
      this.diff = null;
    }
  }

  async push(remote: string | null, branch: string | null, setUpstream: boolean) {
    const res = await this.run(() =>
      git.push(this.path, remote, branch, setUpstream),
    );
    if (res !== null) {
      this.app.notify(res || "Push complete", "success");
      await this.refreshAll();
    }
  }

  async createTag(name: string, message: string | null, target: string | null) {
    const ok = await this.runVoid(
      () => git.createTag(this.path, name, message, target),
      `Tag ${name} created`,
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async deleteTag(name: string) {
    const ok = await this.runVoid(
      () => git.deleteTag(this.path, name),
      `Tag ${name} deleted`,
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async createStash(message: string | null) {
    const ok = await this.run(
      () => git.createStash(this.path, message),
      "Changes stashed",
    );
    if (ok !== null) await this.refreshAll();
    return ok !== null;
  }

  async applyStash(index: number) {
    const ok = await this.runVoid(
      () => git.applyStash(this.path, index),
      "Stash applied",
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async popStash(index: number) {
    const ok = await this.runVoid(
      () => git.popStash(this.path, index),
      "Stash popped",
    );
    if (ok) await this.refreshAll();
    return ok;
  }

  async dropStash(index: number) {
    const ok = await this.runVoid(
      () => git.dropStash(this.path, index),
      "Stash dropped",
    );
    if (ok) await this.refreshAll();
    return ok;
  }
}

class AppStore {
  sessions = $state<RepoSession[]>([]);
  activeId = $state<string | null>(null);
  recents = $state<RecentProject[]>(sortRecents(loadRecents()));
  workspaces = $state<WorkspaceState>(loadWorkspaceState());
  openActions = $state<OpenAction[]>(loadOpenActions());
  aiSettings = $state<AiSettings>(loadAiSettings());

  settingsOpen = $state(false);
  settingsTab = $state<SettingsTab>("appearance");

  errorLog = $state<ErrorLogEntry[]>(loadErrors());

  toast = $state<{ kind: "info" | "error" | "success"; text: string } | null>(
    null,
  );
  progress = $state<string | null>(null);
  confirmState = $state<ConfirmRequest | null>(null);
  private globalBusy = $state(false);
  private toastTimer: ReturnType<typeof setTimeout> | null = null;
  private confirmQueue: ConfirmRequest[] = [];

  /**
   * In-app themed replacement for native confirm dialogs. Multiple concurrent
   * callers queue in order; every request settles exactly once.
   */
  confirm(opts: ConfirmOptions): Promise<boolean | null> {
    return new Promise((resolve) => {
      const request: ConfirmRequest = { ...opts, resolve };
      if (this.confirmState) this.confirmQueue.push(request);
      else this.confirmState = request;
    });
  }

  settleConfirm(value: boolean | null) {
    const current = this.confirmState;
    if (!current) return;
    this.confirmState = this.confirmQueue.shift() ?? null;
    current.resolve(value);
  }

  get confirmActive(): boolean {
    return this.confirmState !== null;
  }

  constructor() {
    void listen<{ operation: string; line: string }>(
      "git-progress",
      (event) => {
        this.progress = event.payload.line;
      },
    ).catch(() => {
      // Progress events are best-effort.
    });

    if (typeof window !== "undefined") {
      window.addEventListener("error", (event) => {
        this.logError(event.message || "Unknown error");
      });
      window.addEventListener("unhandledrejection", (event) => {
        const reason = event.reason;
        this.logError(
          typeof reason === "string"
            ? reason
            : (reason?.message ?? String(reason)),
        );
      });
      window.setInterval(() => {
        if (document.hidden) return;
        for (const session of this.sessions) void session.autoRefresh();
      }, AUTO_REFRESH_INTERVAL);
      // The poll skips while the window is hidden; refocusing would
      // otherwise show up to 30s-stale data, so refresh on reveal.
      document.addEventListener("visibilitychange", () => {
        if (document.hidden) return;
        for (const session of this.sessions) void session.autoRefresh();
      });
    }

    this.normalizeRecentsToWorkspaces();
  }

  get active(): RepoSession | null {
    return this.sessions.find((s) => s.id === this.activeId) ?? null;
  }

  // --- Workspaces ---

  get workspaceList(): Workspace[] {
    return this.workspaces.list;
  }

  get activeWorkspace(): Workspace {
    return (
      this.workspaces.list.find((w) => w.id === this.workspaces.activeId) ??
      this.workspaces.list[0]
    );
  }

  /** Sessions whose project belongs to the active workspace. */
  get visibleSessions(): RepoSession[] {
    const id = this.activeWorkspace.id;
    return this.sessions.filter((s) => s.workspaceId === id);
  }

  workspaceCount(id: string): number {
    return this.recents.filter((r) => r.workspaceId === id).length;
  }

  setActiveWorkspace(id: string) {
    if (id === this.workspaces.activeId) return;
    if (!this.workspaces.list.some((w) => w.id === id)) return;
    this.workspaces = persistWorkspaceState({
      ...this.workspaces,
      activeId: id,
    });
    this.syncVisibleActive();
  }

  createWorkspace(name: string): Workspace | null {
    const clean = normalizeWorkspaceName(name);
    if (!clean || this.workspaces.list.length >= MAX_WORKSPACES) return null;
    const workspace: Workspace = {
      id: makeWorkspaceId(),
      name: clean,
      color: WORKSPACE_COLORS[this.workspaces.list.length % WORKSPACE_COLORS.length],
    };
    this.workspaces = persistWorkspaceState({
      activeId: workspace.id,
      list: [...this.workspaces.list, workspace],
    });
    this.syncVisibleActive();
    return workspace;
  }

  renameWorkspace(id: string, name: string): boolean {
    const clean = normalizeWorkspaceName(name);
    if (!clean) return false;
    this.workspaces = persistWorkspaceState({
      ...this.workspaces,
      list: this.workspaces.list.map((w) =>
        w.id === id ? { ...w, name: clean } : w,
      ),
    });
    return true;
  }

  setWorkspaceColor(id: string, color: string) {
    this.workspaces = persistWorkspaceState({
      ...this.workspaces,
      list: this.workspaces.list.map((w) =>
        w.id === id ? { ...w, color } : w,
      ),
    });
  }

  moveWorkspace(id: string, delta: number) {
    const list = [...this.workspaces.list];
    const index = list.findIndex((w) => w.id === id);
    const target = index + delta;
    if (index < 0 || target < 0 || target >= list.length) return;
    const [workspace] = list.splice(index, 1);
    list.splice(target, 0, workspace);
    this.workspaces = persistWorkspaceState({ ...this.workspaces, list });
  }

  deleteWorkspace(id: string) {
    if (this.workspaces.list.length <= 1) return;
    const remaining = this.workspaces.list.filter((w) => w.id !== id);
    if (remaining.length === this.workspaces.list.length) return;
    const targetId = (
      remaining.find((w) => w.id === DEFAULT_WORKSPACE_ID) ?? remaining[0]
    ).id;
    this.workspaces = persistWorkspaceState({
      activeId:
        this.workspaces.activeId === id ? targetId : this.workspaces.activeId,
      list: remaining,
    });
    this.recents = this.recents.map((r) =>
      r.workspaceId === id ? { ...r, workspaceId: targetId } : r,
    );
    persistRecents(this.recents);
    for (const session of this.sessions) {
      if (session.workspaceId === id) session.workspaceId = targetId;
    }
    this.syncVisibleActive();
  }

  /** Move a project (and its open tab) to another workspace. */
  assignProject(path: string, workspaceId: string) {
    if (!this.workspaces.list.some((w) => w.id === workspaceId)) return;
    const existing = this.recents.find((r) => r.path === path);
    if (existing && existing.workspaceId === workspaceId) return;
    this.recents = this.recents.map((r) =>
      r.path === path ? { ...r, workspaceId } : r,
    );
    persistRecents(this.recents);
    for (const session of this.sessions) {
      if (session.path === path) session.workspaceId = workspaceId;
    }
    this.syncVisibleActive();
  }

  private syncVisibleActive() {
    const visible = this.visibleSessions;
    if (!visible.some((s) => s.id === this.activeId)) {
      this.activeId = visible[0]?.id ?? null;
    }
  }

  private normalizeRecentsToWorkspaces() {
    const ids = new Set(this.workspaces.list.map((w) => w.id));
    const fallback = (
      this.workspaces.list.find((w) => w.id === DEFAULT_WORKSPACE_ID) ??
      this.workspaces.list[0]
    ).id;
    let changed = false;
    const next = this.recents.map((r) => {
      if (ids.has(r.workspaceId)) return r;
      changed = true;
      return { ...r, workspaceId: fallback };
    });
    if (changed) {
      this.recents = next;
      persistRecents(next);
    }
  }

  get busy(): boolean {
    return this.globalBusy || this.sessions.some((s) => s.busy);
  }

  // --- Active-session proxies (keep the component API stable) ---

  get repo() {
    return this.active?.repo ?? null;
  }
  get status() {
    return this.active?.status ?? [];
  }
  get staged() {
    return this.active?.staged ?? [];
  }
  get unstaged() {
    return this.active?.unstaged ?? [];
  }
  get log() {
    return this.active?.log ?? [];
  }
  get logHasMore() {
    return this.active?.logHasMore ?? false;
  }
  get branches() {
    return this.active?.branches ?? [];
  }
  get graph() {
    return this.active?.graph ?? null;
  }
  get graphIncludeRemote() {
    return this.active?.graphIncludeRemote ?? false;
  }
  get localBranches() {
    return this.active?.localBranches ?? [];
  }
  get remoteBranches() {
    return this.active?.remoteBranches ?? [];
  }
  get remotes() {
    return this.active?.remotes ?? [];
  }
  get tags() {
    return this.active?.tags ?? [];
  }
  get stashes() {
    return this.active?.stashes ?? [];
  }
  get user() {
    return this.active?.user ?? null;
  }
  get view(): ViewKey {
    return this.active?.view ?? "changes";
  }
  set view(v: ViewKey) {
    const session = this.active;
    if (!session) return;
    if (session.view === v) return;
    session.view = v;
    // The diff panel belongs to the view that opened it: a working-tree or
    // commit diff never outlives its context, so switching views closes it.
    session.diff = null;
    session.selectedCommit = null;
  }
  get diff(): DiffTarget | null {
    return this.active?.diff ?? null;
  }
  set diff(d: DiffTarget | null) {
    if (this.active) this.active.diff = d;
  }
  get selectedCommit() {
    return this.active?.selectedCommit ?? null;
  }
  get conflict() {
    return this.active?.conflict ?? null;
  }
  get conflictLoading() {
    return this.active?.conflictLoading ?? false;
  }
  get conflicts() {
    return this.active?.conflicts ?? [];
  }
  get conflictDrafts(): Record<string, ConflictDraft> {
    return this.active?.conflictDrafts ?? {};
  }
  get commitMessage(): string {
    return this.active?.commitMessage ?? "";
  }
  set commitMessage(value: string) {
    if (this.active) this.active.commitMessage = value;
  }
  get aiOpen(): boolean {
    return this.active?.aiOpen ?? false;
  }
  get aiMode(): AiMode {
    return this.active?.aiMode ?? "chat";
  }
  get aiEntries(): AiEntry[] {
    return this.active?.aiEntries ?? [];
  }
  get aiDraft(): string {
    return this.active?.aiDraft ?? "";
  }
  set aiDraft(value: string) {
    if (this.active) this.active.aiDraft = value;
  }
  get aiRunning(): boolean {
    return this.active?.aiRunning ?? false;
  }
  get aiStatus(): string | null {
    return this.active?.aiStatus ?? null;
  }
  get aiConfig(): AiConfig {
    return resolveAiConfig(this.aiSettings, this.active?.path ?? null);
  }
  get aiConfigured(): boolean {
    return isAiConfigured(this.aiConfig);
  }
  get aiDisabled(): boolean {
    return this.aiConfig.disabled;
  }

  refreshAll() {
    return this.active?.refreshAll();
  }
  loadMoreLog() {
    return this.active?.loadMoreLog();
  }
  saveUserConfig(name: string, email: string, global: boolean) {
    return this.active?.saveUserConfig(name, email, global);
  }
  openTerminal() {
    return this.active?.openTerminal();
  }
  openFileManager() {
    return this.active?.openFileManager();
  }
  runOpenAction(command: string, terminal = false) {
    return this.active?.runOpenAction(command, terminal);
  }
  loadWorkingDiff(path: string, staged: boolean) {
    return this.active?.loadWorkingDiff(path, staged);
  }
  openConflict(path: string) {
    return this.active?.openConflict(path);
  }
  closeConflict() {
    return this.active?.closeConflict();
  }
  saveConflictDraft(draft: ConflictDraft) {
    return this.active?.saveConflictDraft(draft);
  }
  discardConflictDraft(path: string) {
    return this.active?.discardConflictDraft(path);
  }
  resolveConflict(
    path: string,
    side: "ours" | "theirs" | "base" | null,
    content: string | null,
  ) {
    return this.active?.resolveConflict(path, side, content);
  }
  abortMerge() {
    return this.active?.abortMerge();
  }
  loadCommit(commit: CommitInfo) {
    return this.active?.loadCommit(commit);
  }
  openAi(mode: AiMode = "chat") {
    return this.active?.openAi(mode);
  }
  closeAi() {
    return this.active?.closeAi();
  }
  resetAi() {
    return this.active?.resetAi();
  }
  sendAi() {
    return this.active?.sendAi();
  }
  useAiCommitMessage(text: string) {
    return this.active?.useAiCommitMessage(text);
  }
  setGraphRemote(includeRemote: boolean) {
    return this.active?.setGraphRemote(includeRemote);
  }
  stage(path: string) {
    return this.active?.stage(path);
  }
  unstage(path: string) {
    return this.active?.unstage(path);
  }
  stageAll() {
    return this.active?.stageAll();
  }
  unstageAll() {
    return this.active?.unstageAll();
  }
  discard(path: string) {
    return this.active?.discard(path);
  }
  commit(message: string) {
    return this.active?.commit(message);
  }
  createBranch(name: string, checkout: boolean) {
    return this.active?.createBranch(name, checkout);
  }
  deleteBranch(name: string, force: boolean) {
    return this.active?.deleteBranch(name, force);
  }
  checkout(name: string) {
    return this.active?.checkout(name);
  }
  merge(name: string) {
    return this.active?.merge(name);
  }
  mergePreview(name: string) {
    return this.active?.mergePreview(name);
  }
  addRemote(name: string, url: string) {
    return this.active?.addRemote(name, url);
  }
  removeRemote(name: string) {
    return this.active?.removeRemote(name);
  }
  fetch(remote: string | null) {
    return this.active?.fetch(remote);
  }
  pull(remote: string | null, branch: string | null = null) {
    return this.active?.pull(remote, branch);
  }
  push(remote: string | null, branch: string | null, setUpstream: boolean) {
    return this.active?.push(remote, branch, setUpstream);
  }
  createTag(name: string, message: string | null, target: string | null) {
    return this.active?.createTag(name, message, target);
  }
  deleteTag(name: string) {
    return this.active?.deleteTag(name);
  }
  createStash(message: string | null) {
    return this.active?.createStash(message);
  }
  applyStash(index: number) {
    return this.active?.applyStash(index);
  }
  popStash(index: number) {
    return this.active?.popStash(index);
  }
  dropStash(index: number) {
    return this.active?.dropStash(index);
  }

  // --- Session lifecycle ---

  private async runGlobal<T>(fn: () => Promise<T>): Promise<T | null> {
    this.globalBusy = true;
    try {
      return await fn();
    } catch (e) {
      this.notifyError(e);
      return null;
    } finally {
      this.globalBusy = false;
      this.progress = null;
    }
  }

  private async addSession(info: RepoInfo) {
    // A project keeps the workspace it was assigned to; opening it from the
    // "All projects" view therefore switches to that workspace so the tab is
    // visible. New projects land in the active workspace.
    const targetId =
      this.recents.find((r) => r.path === info.path)?.workspaceId ??
      this.activeWorkspace.id;
    if (targetId !== this.workspaces.activeId) {
      this.workspaces = persistWorkspaceState({
        ...this.workspaces,
        activeId: targetId,
      });
    }

    const existing = this.sessions.find((s) => s.path === info.path);
    if (existing) {
      existing.workspaceId = targetId;
      this.activeId = existing.id;
      await existing.refreshAll();
      void existing.autoFetch();
      this.touchRecent(info.path, info.name, targetId);
      this.notify(`Switched to ${info.name}`, "success");
      return;
    }
    const session = new RepoSession(this, info, targetId);
    this.sessions = [...this.sessions, session];
    this.activeId = session.id;
    await session.refreshAll();
    void session.autoFetch();
    this.touchRecent(info.path, info.name, targetId);
    this.notify(`Opened ${info.name}`, "success");
  }

  closeSession(id: string) {
    const idx = this.sessions.findIndex((s) => s.id === id);
    if (idx < 0) return;
    const remaining = this.sessions.filter((s) => s.id !== id);
    if (this.activeId === id) {
      const workspaceId = this.workspaces.activeId;
      const next = remaining.find((s) => s.workspaceId === workspaceId);
      this.activeId = next?.id ?? null;
    }
    this.sessions = remaining;
  }

  closeRepo() {
    if (this.activeId) this.closeSession(this.activeId);
  }

  async openRepo(path: string) {
    const info = await this.runGlobal(() => git.openRepository(path));
    if (info) await this.addSession(info);
  }

  async initRepo(path: string) {
    const info = await this.runGlobal(() => git.initRepository(path));
    if (info) await this.addSession(info);
  }

  async cloneRepo(url: string, destination: string) {
    const info = await this.runGlobal(() =>
      git.cloneRepository(url, destination),
    );
    if (info) {
      markFetched(info.path);
      await this.addSession(info);
    }
    return info;
  }

  notify(text: string, kind: "info" | "error" | "success" = "info") {
    if (kind === "error") this.logError(text);
    this.showToast(text, kind);
  }

  private showToast(
    text: string,
    kind: "info" | "error" | "success" = "info",
  ) {
    this.toast = { kind, text };
    if (this.toastTimer) {
      clearTimeout(this.toastTimer);
      this.toastTimer = null;
    }
    // Errors stay until dismissed (View log / ✕); success and info time out.
    if (kind !== "error") {
      this.toastTimer = setTimeout(() => (this.toast = null), 4500);
    }
  }

  /** Friendly toast for a raw failure; the detailed text goes to the log. */
  notifyError(e: unknown) {
    this.logError(errorDetail(e));
    this.showToast(friendlyError(e), "error");
  }

  logError(text: string) {
    const message = text.trim() || "Unknown error";
    const entry = createError(message, this.active?.repo?.path);
    this.errorLog = [entry, ...this.errorLog].slice(0, 200);
    persistErrors(this.errorLog);
  }

  clearErrorLog() {
    this.errorLog = [];
    persistErrors(this.errorLog);
  }

  openErrorLog() {
    this.settingsTab = "errors";
    this.settingsOpen = true;
  }

  openAiSettings() {
    this.settingsTab = "ai";
    this.settingsOpen = true;
  }

  setOpenActions(actions: OpenAction[]) {
    this.openActions = persistOpenActions(actions);
  }

  saveAiConfig(scope: "app" | "repo", config: AiConfig) {
    const next: AiSettings = {
      app: this.aiSettings.app,
      repos: { ...this.aiSettings.repos },
    };
    if (scope === "app") {
      next.app = { ...config };
    } else if (this.active) {
      next.repos[this.active.path] = { ...config };
    }
    this.aiSettings = next;
    persistAiSettings(next);
    this.syncAiPanels(next);
  }

  clearRepoAiConfig(path: string) {
    const repos = { ...this.aiSettings.repos };
    delete repos[path];
    const next: AiSettings = { app: this.aiSettings.app, repos };
    this.aiSettings = next;
    persistAiSettings(next);
    this.syncAiPanels(next);
  }

  private syncAiPanels(settings: AiSettings) {
    for (const session of this.sessions) {
      if (session.aiOpen && resolveAiConfig(settings, session.path).disabled) {
        session.closeAi();
      }
    }
  }

  private touchRecent(path: string, name: string, workspaceId: string) {
    const existing = this.recents.find((r) => r.path === path);
    const entry: RecentProject = {
      path,
      name,
      pinned: existing?.pinned ?? false,
      lastOpened: Date.now(),
      workspaceId,
    };
    const next = this.recents.filter((r) => r.path !== path);
    next.push(entry);
    this.recents = sortRecents(next).slice(0, 30);
    persistRecents(this.recents);
  }

  togglePin(path: string) {
    this.recents = sortRecents(
      this.recents.map((r) => (r.path === path ? { ...r, pinned: !r.pinned } : r)),
    );
    persistRecents(this.recents);
  }

  removeRecent(path: string) {
    this.recents = this.recents.filter((r) => r.path !== path);
    persistRecents(this.recents);
  }
}

export const app = new AppStore();
