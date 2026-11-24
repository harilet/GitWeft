export type ConflictChoice = "ours" | "theirs" | "base" | "both";

export interface ConflictBlock {
  id: number;
  startLine: number;
  oursStart: number;
  baseStart: number;
  theirsStart: number;
  oursLines: string[];
  baseLines: string[] | null;
  theirsLines: string[];
  oursLabel: string;
  theirsLabel: string;
  baseLabel: string;
}

export type ConflictSegment =
  | { kind: "text"; lines: string[] }
  | { kind: "conflict"; block: ConflictBlock };

export interface ParsedConflict {
  segments: ConflictSegment[];
  blocks: ConflictBlock[];
}

const START = /^<{7,}(?: (.*?))?\r?$/;
const BASE = /^\|{7,}(?: (.*?))?\r?$/;
const SEP = /^={7,}\r?$/;
const END = /^>{7,}(?: (.*?))?\r?$/;

function markerLabel(match: RegExpExecArray | null, fallback: string): string {
  const value = match?.[1]?.trim();
  return value || fallback;
}

/**
 * Split a working-tree file into plain text and conflict blocks. Both the
 * default (merge) and diff3 marker styles are supported.
 */
export function parseConflicts(content: string): ParsedConflict {
  const lines = content.split("\n");
  const segments: ConflictSegment[] = [];
  const blocks: ConflictBlock[] = [];

  let text: string[] = [];
  let i = 0;

  const flush = () => {
    if (text.length > 0) {
      segments.push({ kind: "text", lines: text });
      text = [];
    }
  };

  while (i < lines.length) {
    const start = START.exec(lines[i]);
    if (!start) {
      text.push(lines[i]);
      i++;
      continue;
    }

    flush();
    const block: ConflictBlock = {
      id: blocks.length,
      startLine: i + 1,
      oursStart: 0,
      baseStart: 0,
      theirsStart: 0,
      oursLines: [],
      baseLines: null,
      theirsLines: [],
      oursLabel: markerLabel(start, "ours"),
      theirsLabel: "theirs",
      baseLabel: "base",
    };

    i++;
    block.oursStart = i + 1;
    while (
      i < lines.length &&
      !BASE.test(lines[i]) &&
      !SEP.test(lines[i]) &&
      !END.test(lines[i])
    ) {
      block.oursLines.push(lines[i]);
      i++;
    }

    if (i < lines.length && BASE.test(lines[i])) {
      block.baseLabel = markerLabel(BASE.exec(lines[i]), "base");
      block.baseLines = [];
      i++;
      block.baseStart = i + 1;
      while (i < lines.length && !SEP.test(lines[i]) && !END.test(lines[i])) {
        block.baseLines.push(lines[i]);
        i++;
      }
    }

    if (i < lines.length && SEP.test(lines[i])) {
      i++;
    }

    block.theirsStart = i + 1;
    while (i < lines.length && !END.test(lines[i])) {
      block.theirsLines.push(lines[i]);
      i++;
    }

    if (i < lines.length && END.test(lines[i])) {
      block.theirsLabel = markerLabel(END.exec(lines[i]), "theirs");
      i++;
    }

    blocks.push(block);
    segments.push({ kind: "conflict", block });
  }

  flush();
  return { segments, blocks };
}

export function defaultChoices(
  blocks: ConflictBlock[],
): Record<number, ConflictChoice> {
  return Object.fromEntries(blocks.map((block) => [block.id, "ours"]));
}

/** One aligned row from comparing ours against theirs line by line. */
export interface AlignedRow {
  kind: "same" | "changed";
  ours: string | null;
  theirs: string | null;
  /** 1-based line number within the ours side, when the row carries one. */
  oursNo: number | null;
  theirsNo: number | null;
}

export interface RowPick {
  ours: boolean;
  theirs: boolean;
}

export type PickAction = "ours" | "theirs";

/**
 * Pair lines from both sides using an LCS walk; runs without common lines
 * are zipped into competing rows (ours line vs theirs line).
 */
export function alignOursTheirs(ours: string[], theirs: string[]): AlignedRow[] {
  const m = ours.length;
  const n = theirs.length;
  const dp: number[][] = Array.from({ length: m + 1 }, () =>
    new Array<number>(n + 1).fill(0),
  );
  for (let i = m - 1; i >= 0; i--) {
    for (let j = n - 1; j >= 0; j--) {
      dp[i][j] =
        ours[i] === theirs[j]
          ? dp[i + 1][j + 1] + 1
          : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }

  const rows: AlignedRow[] = [];
  let i = 0;
  let j = 0;
  while (i < m || j < n) {
    if (i < m && j < n && ours[i] === theirs[j]) {
      rows.push({
        kind: "same",
        ours: ours[i],
        theirs: theirs[j],
        oursNo: i + 1,
        theirsNo: j + 1,
      });
      i++;
      j++;
      continue;
    }
    const i0 = i;
    const j0 = j;
    while (i < m || j < n) {
      if (i < m && j < n && ours[i] === theirs[j]) break;
      if (i < m && j < n && dp[i + 1][j] >= dp[i][j + 1]) i++;
      else if (i < m && j < n) j++;
      else if (i < m) i++;
      else j++;
    }
    const oursChunk = ours.slice(i0, i).map((text, k) => ({
      text,
      no: i0 + k + 1,
    }));
    const theirsChunk = theirs.slice(j0, j).map((text, k) => ({
      text,
      no: j0 + k + 1,
    }));
    for (let k = 0; k < Math.max(oursChunk.length, theirsChunk.length); k++) {
      const o = oursChunk[k] ?? null;
      const t = theirsChunk[k] ?? null;
      rows.push({
        kind: "changed",
        ours: o?.text ?? null,
        theirs: t?.text ?? null,
        oursNo: o?.no ?? null,
        theirsNo: t?.no ?? null,
      });
    }
  }
  return rows;
}

/** Row picks matching a whole-block side choice, as the starting state. */
export function defaultPicks(
  rows: AlignedRow[],
  choice: ConflictChoice,
): Record<number, RowPick> {
  const picks: Record<number, RowPick> = {};
  for (let index = 0; index < rows.length; index++) {
    const row = rows[index];
    if (row.kind === "same") continue;
    if (choice === "ours")
      picks[index] = { ours: row.ours !== null, theirs: false };
    else if (choice === "theirs")
      picks[index] = { ours: false, theirs: row.theirs !== null };
    else picks[index] = { ours: row.ours !== null, theirs: row.theirs !== null };
  }
  return picks;
}

/** Compose the merged lines of one block from its row picks. */
export function composePickLines(
  rows: AlignedRow[],
  picks: Record<number, RowPick>,
): string[] {
  const out: string[] = [];
  for (let index = 0; index < rows.length; index++) {
    const row = rows[index];
    if (row.kind === "same") {
      out.push(row.ours ?? "");
      continue;
    }
    const pick = picks[index];
    if (!pick) continue;
    if (pick.ours && row.ours !== null) out.push(row.ours);
    if (pick.theirs && row.theirs !== null) out.push(row.theirs);
  }
  return out;
}

export function buildResolved(
  segments: ConflictSegment[],
  choices: Record<number, ConflictChoice>,
  customBlocks: Record<number, string> = {},
): string {
  const out: string[] = [];
  for (const segment of segments) {
    if (segment.kind === "text") {
      out.push(...segment.lines);
      continue;
    }
    const block = segment.block;
    const custom = customBlocks[block.id];
    if (custom !== undefined) {
      if (custom.length > 0) out.push(...custom.split("\n"));
      continue;
    }
    const choice = choices[block.id] ?? "ours";
    if (choice === "ours") {
      out.push(...block.oursLines);
    } else if (choice === "theirs") {
      out.push(...block.theirsLines);
    } else if (choice === "base") {
      out.push(...(block.baseLines ?? []));
    } else if (choice === "both") {
      out.push(...block.oursLines, ...block.theirsLines);
    }
  }
  return out.join("\n");
}
