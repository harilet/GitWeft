<script lang="ts">
  import { autofocus } from "../actions";
  import { app } from "../store.svelte";
  import { MAX_WORKSPACES } from "../workspaces";

  let open = $state(false);
  let creating = $state(false);
  let draft = $state("");

  const current = $derived(app.activeWorkspace);

  function close() {
    open = false;
    creating = false;
    draft = "";
  }

  function toggle() {
    if (open) {
      close();
      return;
    }
    open = true;
    creating = false;
  }

  function choose(id: string) {
    app.setActiveWorkspace(id);
    close();
  }

  function create() {
    if (!draft.trim()) return;
    const workspace = app.createWorkspace(draft);
    if (workspace) close();
  }

  function onkey(e: KeyboardEvent) {
    if (e.key === "Escape" && open) close();
  }
</script>

<svelte:window onkeydown={onkey} />

<div class="ws-switch">
  <button
    class="ws-btn"
    aria-haspopup="menu"
    aria-expanded={open}
    title="Switch workspace"
    onclick={toggle}
  >
    <span class="ws-dot" style:background={current.color}></span>
    <span class="ws-current">{current.name}</span>
    <span class="ws-caret" aria-hidden="true">▾</span>
  </button>

  {#if open}
    <!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
    <div class="ws-backdrop" role="presentation" onclick={close}></div>
    <div class="ws-menu" role="menu" aria-label="Workspaces">
      {#each app.workspaceList as workspace (workspace.id)}
        <button
          class="ws-item"
          class:active={workspace.id === current.id}
          role="menuitemradio"
          aria-checked={workspace.id === current.id}
          onclick={() => choose(workspace.id)}
        >
          <span class="ws-dot" style:background={workspace.color}></span>
          <span class="ws-item-name">{workspace.name}</span>
          <span class="ws-count">{app.workspaceCount(workspace.id)}</span>
        </button>
      {/each}

      <div class="ws-sep" role="separator"></div>

      {#if creating}
        <form
          class="ws-create"
          onsubmit={(e) => {
            e.preventDefault();
            create();
          }}
        >
          <input
            class="input"
            bind:value={draft}
            maxlength={40}
            placeholder="Workspace name"
            aria-label="New workspace name"
            use:autofocus
          />
          <button
            class="btn sm primary"
            type="submit"
            disabled={!draft.trim()}>Add</button
          >
        </form>
      {:else}
        {#if app.workspaceList.length < MAX_WORKSPACES}
          <button
            class="ws-item ws-action"
            role="menuitem"
            onclick={() => (creating = true)}>+ New workspace</button
          >
        {/if}
        <button
          class="ws-item ws-action"
          role="menuitem"
          onclick={() => {
            close();
            app.settingsTab = "workspaces";
            app.settingsOpen = true;
          }}>Manage workspaces…</button
        >
      {/if}
    </div>
  {/if}
</div>

<style>
  .ws-switch {
    position: relative;
    display: flex;
    align-items: stretch;
    flex: 0 0 auto;
    max-width: 210px;
  }
  .ws-btn {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 12px;
    border: none;
    border-right: 1px solid var(--border-color);
    background: transparent;
    color: var(--muted-color);
    font-family: inherit;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.1em;
    cursor: pointer;
    max-width: 210px;
    transition:
      background 0.15s ease,
      color 0.15s ease;
  }
  .ws-btn:hover {
    background: var(--hover-color);
    color: var(--text-color);
  }
  .ws-dot {
    width: 8px;
    height: 8px;
    flex: 0 0 auto;
    border: 1px solid rgba(0, 0, 0, 0.35);
  }
  .ws-current {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ws-caret {
    font-size: 9px;
    opacity: 0.7;
  }
  .ws-backdrop {
    position: fixed;
    inset: 0;
    z-index: 55;
  }
  .ws-menu {
    position: absolute;
    top: calc(100% + 1px);
    left: 0;
    z-index: 60;
    min-width: 230px;
    max-height: 60vh;
    overflow: auto;
    display: flex;
    flex-direction: column;
    background: var(--surface-color);
    border: 1px solid var(--border-strong);
    box-shadow: 0 24px 48px rgba(0, 0, 0, 0.6);
  }
  .ws-item {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    padding: 8px 12px;
    border: none;
    border-bottom: 1px solid var(--border-color);
    background: transparent;
    color: var(--text-color);
    font-family: inherit;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.09em;
    text-align: start;
    cursor: pointer;
    white-space: nowrap;
  }
  .ws-item:hover {
    background: var(--hover-color);
  }
  .ws-item.active {
    color: var(--primary-color);
  }
  .ws-item:last-child {
    border-bottom: none;
  }
  .ws-item-name {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .ws-count {
    margin-left: auto;
    color: var(--muted-color);
    font-size: 10px;
    letter-spacing: 0.05em;
  }
  .ws-sep {
    height: 1px;
    flex: 0 0 auto;
    background: var(--border-strong);
  }
  .ws-action {
    color: var(--muted-color);
  }
  .ws-create {
    display: flex;
    gap: 6px;
    padding: 8px;
    border-bottom: 1px solid var(--border-color);
  }
  .ws-create .input {
    min-width: 0;
    flex: 1;
  }
</style>
