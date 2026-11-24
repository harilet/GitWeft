<script lang="ts">
  import {
    type AlignedRow,
    type PickAction,
    type RowPick,
  } from "../conflicts";

  let {
    rows,
    picks,
    onpick,
  }: {
    rows: AlignedRow[];
    picks: Record<number, RowPick>;
    onpick: (index: number, action: PickAction) => void;
  } = $props();

  function stateLabel(pick: RowPick | undefined): string {
    const ours = pick?.ours ?? false;
    const theirs = pick?.theirs ?? false;
    if (ours && theirs) return "both";
    if (ours) return "ours";
    if (theirs) return "theirs";
    return "drop";
  }
</script>

<div class="picks main-scrollbar">
  {#each rows as row, i (i)}
    {@const pick = picks[i]}
    {#if row.kind === "same"}
      <div class="prow">
        <span class="pcell same">
          <span class="no">{row.oursNo}</span>
          <span class="code">{row.ours}</span>
        </span>
        <span class="pmid" title="Unchanged on both sides">
          <span class="pmark">same</span>
        </span>
        <span class="pcell same">
          <span class="no">{row.theirsNo}</span>
          <span class="code">{row.theirs}</span>
        </span>
      </div>
    {:else}
      <div class="prow">
        <button
          type="button"
          class="pcell ours"
          class:off={!pick?.ours}
          class:empty={row.ours === null}
          disabled={row.ours === null}
          aria-pressed={!!pick?.ours}
          title={
            row.ours === null
              ? "No ours line here"
              : pick?.ours
                ? `Drop ours line ${row.oursNo}`
                : `Keep ours line ${row.oursNo}`
          }
          onclick={() => onpick(i, "ours")}
        >
          <span class="no">{row.oursNo ?? "·"}</span>
          <span class="code">{row.ours ?? "—"}</span>
        </button>
        <span class="pmid" class:dropped={!(pick?.ours || pick?.theirs)}>
          <span class="pmark">{stateLabel(pick)}</span>
        </span>
        <button
          type="button"
          class="pcell theirs"
          class:off={!pick?.theirs}
          class:empty={row.theirs === null}
          disabled={row.theirs === null}
          aria-pressed={!!pick?.theirs}
          title={
            row.theirs === null
              ? "No theirs line here"
              : pick?.theirs
                ? `Drop theirs line ${row.theirsNo}`
                : `Keep theirs line ${row.theirsNo}`
          }
          onclick={() => onpick(i, "theirs")}
        >
          <span class="no">{row.theirsNo ?? "·"}</span>
          <span class="code">{row.theirs ?? "—"}</span>
        </button>
      </div>
    {/if}
  {/each}
</div>

<style>
  .picks {
    max-height: 420px;
    overflow: auto;
  }
  .prow {
    display: grid;
    grid-template-columns: 1fr 64px 1fr;
    border-bottom: 1px solid color-mix(
      in srgb,
      var(--border-color) 55%,
      transparent
    );
  }
  .prow:last-child {
    border-bottom: none;
  }
  .pcell {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    min-width: 0;
    min-height: 26px;
    padding: 3px 10px;
    border: none;
    background: transparent;
    color: var(--text-color);
    font-family: var(--font-mono);
    font-size: 12px;
    line-height: 1.55;
    text-align: left;
  }
  .pcell.same {
    cursor: default;
  }
  button.pcell {
    cursor: pointer;
  }
  button.pcell:hover:not(:disabled) {
    background: var(--hover-color);
  }
  .pcell .no {
    flex: 0 0 auto;
    width: 3.5ch;
    text-align: right;
    color: var(--muted-color);
    font-size: 10px;
    line-height: 1.9;
    opacity: 0.75;
    user-select: none;
  }
  .pcell .code {
    flex: 1 1 auto;
    min-width: 0;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .pcell.ours:not(.off) {
    background: color-mix(in srgb, var(--primary-color) 6%, transparent);
  }
  .pcell.theirs:not(.off) {
    background: color-mix(in srgb, var(--yellow) 6%, transparent);
  }
  .pcell.ours:not(.off):hover {
    background: color-mix(in srgb, var(--primary-color) 10%, transparent);
  }
  .pcell.theirs:not(.off):hover {
    background: color-mix(in srgb, var(--yellow) 10%, transparent);
  }
  .pcell.off {
    background: transparent;
  }
  .pcell.off .code {
    opacity: 0.3;
    text-decoration: line-through;
    text-decoration-color: color-mix(in srgb, var(--text-color) 40%, transparent);
  }
  .pcell.off:hover:not(:disabled) .code {
    opacity: 0.6;
  }
  .pcell.empty {
    cursor: default;
  }
  .pcell.empty .code {
    opacity: 0.15;
  }
  .pmid {
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 0;
    border-inline: 1px solid
      color-mix(in srgb, var(--border-color) 55%, transparent);
  }
  .pmark {
    font-size: 10px;
    color: var(--muted-color);
    text-transform: uppercase;
    letter-spacing: 0.08em;
    white-space: nowrap;
  }
  .pmid.dropped .pmark {
    opacity: 0.5;
  }
</style>
