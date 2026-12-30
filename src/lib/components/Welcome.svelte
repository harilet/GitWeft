<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { app } from "../store.svelte";
  import { autofocus } from "../actions";
  import Modal from "./Modal.svelte";

  let showClone = $state(false);
  let cloneUrl = $state("");
  let cloneDest = $state("");
  let cloning = $state(false);

  let showAll = $state(false);
  let movingPath = $state<string | null>(null);

  const shownRecents = $derived(
    showAll
      ? app.recents
      : app.recents.filter(
          (r) => r.workspaceId === app.activeWorkspace.id,
        ),
  );

  const moving = $derived(
    app.recents.find((r) => r.path === movingPath) ?? null,
  );

  function countFor(id: string): number {
    return app.recents.filter((r) => r.workspaceId === id).length;
  }

  function workspaceColor(id: string): string {
    return app.workspaceList.find((w) => w.id === id)?.color ?? "transparent";
  }

  function workspaceName(id: string): string {
    return app.workspaceList.find((w) => w.id === id)?.name ?? "";
  }

  function selectWorkspace(id: string) {
    showAll = false;
    app.setActiveWorkspace(id);
  }

  // Accept remote URLs (https/ssh/git@) or absolute local paths.
  const cloneUrlShape = $derived.by(() => {
    const url = cloneUrl.trim();
    if (!url) return null;
    if (/^(https?|ssh):\/\//i.test(url)) return true;
    if (/^git@[\w.-]+[:/]/.test(url)) return true;
    if (/^~?[./]*(\/|\\)/.test(url)) return true;
    return false;
  });

  async function pickDirectory(): Promise<string | null> {
    const selected = await open({ directory: true, multiple: false });
    return typeof selected === "string" ? selected : null;
  }

  async function openRepo() {
    const dir = await pickDirectory();
    if (dir) await app.openRepo(dir);
  }

  async function initRepo() {
    const dir = await pickDirectory();
    if (dir) await app.initRepo(dir);
  }

  async function pickDestination() {
    const dir = await pickDirectory();
    if (dir) cloneDest = dir;
  }

  async function doClone() {
    if (!cloneUrl.trim() || !cloneDest.trim()) return;
    cloning = true;
    const info = await app.cloneRepo(cloneUrl.trim(), cloneDest.trim());
    cloning = false;
    if (info) {
      showClone = false;
      cloneUrl = "";
      cloneDest = "";
    }
  }
</script>

<div class="landing">
  <div class="landing-body">
    <section class="panel">
      <div class="panel-scroll main-scrollbar">
        <h1 class="hero">Pick up where<br /><span class="accent">you left off.</span></h1>

        <div class="ws-chips" role="group" aria-label="Workspaces">
          {#each app.workspaceList as workspace (workspace.id)}
            <button
              class="ws-chip"
              class:active={!showAll &&
                workspace.id === app.activeWorkspace.id}
              title={`Show ${workspace.name}`}
              onclick={() => selectWorkspace(workspace.id)}
            >
              <span
                class="ws-chip-dot"
                style:background={workspace.color}
              ></span>
              <span class="ws-chip-name">{workspace.name}</span>
              <span class="ws-chip-count">{countFor(workspace.id)}</span>
            </button>
          {/each}
          <button
            class="ws-chip all"
            class:active={showAll}
            title="Show projects from every workspace"
            onclick={() => (showAll = true)}>All projects</button
          >
        </div>

        <div class="recent-list">
          {#each shownRecents as r (r.path)}
            <div class="recent-row" class:pinned={r.pinned}>
              <button
                class="recent-main"
                onclick={() => app.openRepo(r.path)}
                title={r.path}
              >
                <span class="recent-text">
                  <span class="recent-name">
                    {#if showAll}
                      <span
                        class="recent-ws-dot"
                        style:background={workspaceColor(r.workspaceId)}
                        title={workspaceName(r.workspaceId)}
                      ></span>
                    {/if}
                    {r.name}
                  </span>
                  <span class="recent-path">{r.path}</span>
                </span>
                <span class="recent-arrow">&nearr;</span>
              </button>
              {#if app.workspaceList.length > 1}
                <button
                  class="row-action"
                  title="Move to workspace"
                  aria-label="Move to workspace"
                  onclick={() => (movingPath = r.path)}>⇄</button
                >
              {/if}
              <button
                class="row-action pin"
                class:active={r.pinned}
                title={r.pinned ? "Unpin project" : "Pin project"}
                aria-label={r.pinned ? "Unpin project" : "Pin project"}
                onclick={() => app.togglePin(r.path)}
              >
                {r.pinned ? "★" : "☆"}
              </button>
              <button
                class="row-action"
                title="Remove from recents"
                aria-label="Remove from recents"
                onclick={() => app.removeRecent(r.path)}>✕</button
              >
            </div>
          {:else}
            <div class="empty">
              {#if showAll}
                No recent projects
              {:else}
                No projects in {app.activeWorkspace.name}. Open a repository to
                add it here.
              {/if}
            </div>
          {/each}
        </div>
      </div>
    </section>

    <section class="panel left-border">
      <div class="panel-scroll main-scrollbar">
        <h1 class="hero">Start a<br /><span class="accent">new project.</span></h1>

        <div class="action-list">
          <button class="action-row" onclick={openRepo}>
            <span class="action-text">
              <span class="action-title">Open repository</span>
              <span class="action-sub">Browse an existing local Git project.</span>
            </span>
            <span class="action-arrow">&nearr;</span>
          </button>

          <button class="action-row" onclick={initRepo}>
            <span class="action-text">
              <span class="action-title">Initialize</span>
              <span class="action-sub">Create a new repository in a folder.</span>
            </span>
            <span class="action-arrow">&nearr;</span>
          </button>

          <button class="action-row" onclick={() => (showClone = true)}>
            <span class="action-text">
              <span class="action-title">Clone</span>
              <span class="action-sub">Fetch a remote repository to disk.</span>
            </span>
            <span class="action-arrow">&nearr;</span>
          </button>
        </div>
      </div>
    </section>
  </div>
</div>

{#if showClone}
  <Modal title="Clone repository" locked={cloning} onclose={() => (showClone = false)}>
    <label class="field">
      <span>Remote URL</span>
      <input
        class="input"
        placeholder="https://github.com/user/repo.git"
        bind:value={cloneUrl}
        disabled={cloning}
        use:autofocus
      />
      {#if cloneUrlShape === false}
        <span class="field-hint"
          >Use an https://, ssh:// or git@host repo URL, or an absolute local
          path.</span
        >
      {/if}
    </label>
    <label class="field">
      <span>Destination</span>
      <div class="row">
        <input
          class="input"
          placeholder="/path/to/clone/into"
          bind:value={cloneDest}
          disabled={cloning}
        />
        <button class="btn" disabled={cloning} onclick={pickDestination}
          >Browse</button
        >
      </div>
    </label>
    {#if cloning}
      <div class="clone-status">
        <span class="label">Progress</span>
        <span class="clone-line">
          {app.progress ?? "Starting…"}
        </span>
      </div>
    {/if}
    {#snippet footer()}
      <button
        class="btn"
        disabled={cloning}
        onclick={() => (showClone = false)}>Cancel</button
      >
      <button
        class="btn primary"
        disabled={cloning ||
          !cloneUrl.trim() ||
          !cloneDest.trim() ||
          cloneUrlShape === false}
        onclick={doClone}
      >
        {cloning ? "Cloning…" : "Clone"}
      </button>
    {/snippet}
  </Modal>
{/if}

{#if moving}
  <Modal title="Move project" onclose={() => (movingPath = null)}>
    <p class="move-desc">
      Move <strong>{moving.name}</strong> to another workspace. Its open tab
      moves with it; nothing on disk changes.
    </p>
    <div class="move-list">
      {#each app.workspaceList as workspace (workspace.id)}
        <button
          class="action-row move-row"
          disabled={workspace.id === moving.workspaceId}
          onclick={() => {
            app.assignProject(moving.path, workspace.id);
            movingPath = null;
          }}
        >
          <span
            class="ws-chip-dot"
            style:background={workspace.color}
          ></span>
          <span class="action-text">
            <span class="action-title">{workspace.name}</span>
            <span class="action-sub">
              {workspace.id === moving.workspaceId
                ? "Current workspace"
                : `${countFor(workspace.id)} projects`}
            </span>
          </span>
        </button>
      {/each}
    </div>
    {#snippet footer()}
      <button class="btn" onclick={() => (movingPath = null)}>Close</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .landing {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    overflow: hidden;
  }
  .landing-body {
    display: flex;
    flex: 1;
    min-height: 0;
  }
  .panel {
    display: flex;
    flex-direction: column;
    width: 50%;
    min-width: 0;
    height: 100%;
  }
  .panel-scroll {
    padding: 40px 22px;
    flex: 1;
    min-height: 0;
  }
  .hero {
    margin: 0 0 34px 0;
    font-size: clamp(30px, 4.4vw, 58px);
    line-height: 1.02;
    font-weight: 700;
    letter-spacing: -0.03em;
    color: var(--text-color);
  }

  .ws-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-bottom: 18px;
  }
  .ws-chip {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    padding: 5px 9px;
    border: 1px solid var(--border-color);
    background: transparent;
    color: var(--muted-color);
    font-family: inherit;
    font-size: 10px;
    text-transform: uppercase;
    letter-spacing: 0.08em;
    cursor: pointer;
    transition:
      background 0.15s ease,
      border-color 0.15s ease,
      color 0.15s ease;
  }
  .ws-chip:hover {
    background: var(--hover-color);
    border-color: var(--border-strong);
    color: var(--text-color);
  }
  .ws-chip.active {
    color: var(--primary-color);
    border-color: color-mix(in srgb, var(--primary-color) 45%, transparent);
    background: color-mix(in srgb, var(--primary-color) 10%, transparent);
  }
  .ws-chip-dot {
    width: 8px;
    height: 8px;
    flex: 0 0 auto;
    border: 1px solid rgba(0, 0, 0, 0.35);
  }
  .ws-chip-name {
    max-width: 160px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ws-chip-count {
    font-size: 9px;
    letter-spacing: 0.04em;
    color: var(--muted-color);
  }
  .recent-ws-dot {
    display: inline-block;
    width: 7px;
    height: 7px;
    margin-right: 7px;
    border: 1px solid rgba(0, 0, 0, 0.35);
    vertical-align: baseline;
  }

  .recent-list {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--border-color);
  }
  .recent-row {
    display: flex;
    align-items: stretch;
    border-bottom: 1px solid var(--border-color);
    transition: background 0.15s ease;
  }
  .recent-row:hover {
    background: var(--hover-color);
  }
  .recent-main {
    display: flex;
    align-items: center;
    gap: 14px;
    flex: 1;
    min-width: 0;
    padding: 13px 4px 13px 12px;
    border: none;
    background: transparent;
    color: var(--text-color);
    text-align: left;
    cursor: pointer;
    font-family: inherit;
  }
  .recent-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex: 1;
    min-width: 0;
  }
  .recent-name {
    font-size: 13px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .recent-path {
    font-size: 11px;
    color: var(--muted-color);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .recent-arrow {
    color: var(--muted-color);
    flex-shrink: 0;
    padding-right: 10px;
  }
  .recent-row:hover .recent-arrow {
    color: var(--primary-color);
  }
  .row-action {
    border: none;
    border-left: 1px solid var(--border-color);
    background: transparent;
    color: var(--muted-color);
    cursor: pointer;
    width: 38px;
    flex: 0 0 auto;
    font-family: inherit;
    font-size: 13px;
    transition:
      background 0.15s ease,
      color 0.15s ease;
  }
  .row-action:hover {
    background: var(--hover-color);
    color: var(--text-color);
  }
  .row-action.pin.active {
    color: var(--yellow);
  }

  .action-list {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--border-color);
  }
  .action-row {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 15px 12px 15px 4px;
    border: none;
    border-bottom: 1px solid var(--border-color);
    background: transparent;
    color: var(--text-color);
    text-align: left;
    cursor: pointer;
    font-family: inherit;
    transition:
      background 0.15s ease,
      padding 0.15s ease;
  }
  .action-row:hover {
    background: var(--hover-color);
    padding-left: 12px;
  }
  .action-text {
    display: flex;
    flex-direction: column;
    gap: 3px;
    flex: 1;
    min-width: 0;
  }
  .action-title {
    font-size: 13px;
    font-weight: 600;
  }
  .action-sub {
    font-size: 11px;
    color: var(--muted-color);
  }
  .action-arrow {
    color: var(--muted-color);
    flex-shrink: 0;
  }
  .action-row:hover .action-arrow {
    color: var(--primary-color);
  }

  .move-desc {
    margin: 0 0 10px 0;
    font-size: 12px;
    line-height: 1.6;
    color: var(--muted-color);
  }
  .move-desc strong {
    color: var(--text-color);
    font-weight: 600;
  }
  .move-list {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--border-color);
  }
  .move-row {
    width: 100%;
    padding-left: 4px;
  }
  .move-row:disabled {
    opacity: 0.5;
    cursor: default;
    background: transparent;
    padding-left: 4px;
  }

  .clone-status {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    background: var(--surface-2);
    border: 1px solid var(--border-color);
    margin-bottom: 8px;
  }
  .clone-status .label {
    color: var(--primary-color);
  }
  .clone-line {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--muted-color);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .field-hint {
    display: block;
    margin-top: 6px;
    font-size: 11px;
    color: var(--yellow);
  }
</style>
