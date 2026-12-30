use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use git2::build::CheckoutBuilder;
use git2::{
    BranchType, DiffFormat, DiffOptions, IndexAddOption, Repository, Status, StatusOptions,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn open(path: &Path) -> Result<Repository, String> {
    Repository::open(path).map_err(|e| e.message().to_string())
}

fn resolve_commit<'a>(repo: &'a Repository, rev: &str) -> Result<git2::Commit<'a>, String> {
    let object = repo
        .revparse_single(rev)
        .map_err(|e| format!("Cannot resolve revision '{}': {}", rev, e.message()))?;
    object
        .peel_to_commit()
        .map_err(|e| format!("Revision '{}' is not a commit: {}", rev, e.message()))
}

fn commit_info(oid: git2::Oid, commit: &git2::Commit<'_>) -> CommitInfo {
    let author = commit.author();
    CommitInfo {
        oid: oid.to_string(),
        short: short(oid),
        summary: commit.summary().unwrap_or("").to_string(),
        message: commit.message().unwrap_or("").to_string(),
        author: author.name().unwrap_or("").to_string(),
        email: author.email().unwrap_or("").to_string(),
        time: commit.time().seconds(),
        parents: commit.parent_ids().map(|p| p.to_string()).collect(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoInfo {
    path: String,
    name: String,
    branch: String,
    head: String,
    detached: bool,
    unborn: bool,
    dirty: bool,
    ahead: usize,
    behind: usize,
    merging: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStatus {
    path: String,
    index: String,
    worktree: String,
    staged: bool,
    unstaged: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictFile {
    path: String,
    /// Working-tree contents. Empty for binary files and missing paths.
    content: String,
    binary: bool,
    /// Text versions from index stages 2 (ours), 3 (theirs) and 1 (base).
    ours: Option<String>,
    theirs: Option<String>,
    base: Option<String>,
    has_ours: bool,
    has_theirs: bool,
    has_base: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    oid: String,
    short: String,
    summary: String,
    message: String,
    author: String,
    email: String,
    time: i64,
    parents: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchInfo {
    name: String,
    is_head: bool,
    is_remote: bool,
    merged: bool,
    upstream: Option<String>,
    ahead: usize,
    behind: usize,
    target: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInfo {
    name: String,
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInfo {
    name: String,
    target: String,
    message: String,
    annotated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StashInfo {
    index: usize,
    message: String,
    oid: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserConfig {
    name: String,
    email: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitProgress {
    operation: String,
    line: String,
}

fn short(oid: git2::Oid) -> String {
    let s = oid.to_string();
    s.chars().take(7).collect()
}

fn current_branch(repo: &Repository) -> (String, bool, bool) {
    match repo.head() {
        Ok(head) => {
            if repo.head_detached().unwrap_or(false) {
                ("(detached HEAD)".to_string(), true, false)
            } else {
                (head.shorthand().unwrap_or("HEAD").to_string(), false, false)
            }
        }
        Err(e) if e.code() == git2::ErrorCode::UnbornBranch => {
            let name = repo
                .find_reference("HEAD")
                .ok()
                .and_then(|r| r.symbolic_target().map(String::from))
                .and_then(|t| t.strip_prefix("refs/heads/").map(String::from))
                .unwrap_or_else(|| "main".to_string());
            (name, false, true)
        }
        Err(_) => ("(unknown)".to_string(), false, true),
    }
}

fn is_dirty(repo: &Repository) -> bool {
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    repo.statuses(Some(&mut opts))
        .map(|s| !s.is_empty())
        .unwrap_or(false)
}

fn ahead_behind(repo: &Repository) -> (usize, usize) {
    let head = match repo.head() {
        Ok(h) => h,
        Err(_) => return (0, 0),
    };
    if repo.head_detached().unwrap_or(false) {
        return (0, 0);
    }
    let branch = match repo.find_branch(head.shorthand().unwrap_or(""), BranchType::Local) {
        Ok(b) => b,
        Err(_) => return (0, 0),
    };
    let upstream = match branch.upstream() {
        Ok(u) => u,
        Err(_) => return (0, 0),
    };
    let local = match head.target() {
        Some(o) => o,
        None => return (0, 0),
    };
    let remote = match upstream.get().target() {
        Some(o) => o,
        None => return (0, 0),
    };
    repo.graph_ahead_behind(local, remote).unwrap_or((0, 0))
}

fn repo_info(path: &Path, repo: &Repository, dirty: bool) -> RepoInfo {
    let (branch, detached, unborn) = current_branch(repo);
    let head = repo
        .head()
        .ok()
        .and_then(|h| h.target())
        .map(short)
        .unwrap_or_default();
    let (ahead, behind) = ahead_behind(repo);

    RepoInfo {
        path: path.to_string_lossy().to_string(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string()),
        branch,
        head,
        detached,
        unborn,
        dirty,
        ahead,
        behind,
        merging: matches!(repo.state(), git2::RepositoryState::Merge),
    }
}

#[tauri::command(async)]
pub fn open_repository(path: String) -> Result<RepoInfo, String> {
    let p = PathBuf::from(&path);
    let repo = open(&p)?;
    // Worktrees expose the main workdir via workdir().
    let info_path = repo.workdir().unwrap_or(&p).to_path_buf();
    let dirty = is_dirty(&repo);
    Ok(repo_info(&info_path, &repo, dirty))
}

#[tauri::command(async)]
pub fn init_repository(path: String) -> Result<RepoInfo, String> {
    let p = PathBuf::from(&path);
    std::fs::create_dir_all(&p).map_err(err)?;
    let repo = Repository::init(&p).map_err(|e| e.message().to_string())?;
    let dirty = is_dirty(&repo);
    Ok(repo_info(&p, &repo, dirty))
}

#[tauri::command(async)]
pub fn get_repository_info(repository: String) -> Result<RepoInfo, String> {
    let path = PathBuf::from(&repository);
    let repo = open(&path)?;
    let dirty = is_dirty(&repo);
    Ok(repo_info(&path, &repo, dirty))
}

#[tauri::command(async)]
pub fn get_snapshot(
    repository: String,
    log_limit: Option<usize>,
    include_remote: bool,
) -> Result<Snapshot, String> {
    let p = PathBuf::from(&repository);
    let mut repo = open(&p)?;

    let status = status_entries(&repo)?;
    let dirty = !status.is_empty();
    let workdir = repo.workdir().unwrap_or(&p).to_path_buf();
    let info = repo_info(&workdir, &repo, dirty);
    let log = log_entries(&repo, log_limit.unwrap_or(300), 0)?;
    let branches = branch_entries(&repo)?;
    let graph = branch_graph(&repo, include_remote)?;
    let remotes = remote_entries(&repo)?;
    let tags = tag_entries(&repo)?;
    let stashes = stash_entries(&mut repo)?;
    let user = user_config(&repo)?;

    Ok(Snapshot {
        repo: info,
        status,
        log,
        branches,
        graph,
        remotes,
        tags,
        stashes,
        user,
    })
}

#[tauri::command(async)]
pub fn clone_repository(
    app: AppHandle,
    url: String,
    destination: String,
) -> Result<RepoInfo, String> {
    let dest = PathBuf::from(&destination);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(err)?;
    }
    run_git_streaming(
        Path::new("."),
        &["clone", "--progress", &url, &destination],
        &app,
        "clone",
    )?;
    let repo = open(&dest)?;
    let dirty = is_dirty(&repo);
    Ok(repo_info(&dest, &repo, dirty))
}

fn status_letters(s: Status) -> (String, bool, bool) {
    if s.contains(Status::CONFLICTED) {
        return ("U".to_string(), true, true);
    }
    let idx = if s.contains(Status::INDEX_NEW) {
        "A"
    } else if s.contains(Status::INDEX_MODIFIED) {
        "M"
    } else if s.contains(Status::INDEX_DELETED) {
        "D"
    } else if s.contains(Status::INDEX_RENAMED) {
        "R"
    } else if s.contains(Status::INDEX_TYPECHANGE) {
        "T"
    } else {
        " "
    };
    let wt = if s.contains(Status::WT_NEW) {
        "?"
    } else if s.contains(Status::WT_MODIFIED) {
        "M"
    } else if s.contains(Status::WT_DELETED) {
        "D"
    } else if s.contains(Status::WT_RENAMED) {
        "R"
    } else if s.contains(Status::WT_TYPECHANGE) {
        "T"
    } else {
        " "
    };
    (format!("{idx}{wt}"), idx != " ", wt != " ")
}

fn status_entries(repo: &Repository) -> Result<Vec<FileStatus>, String> {
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    let statuses = repo
        .statuses(Some(&mut opts))
        .map_err(|e| e.message().to_string())?;

    let mut out = Vec::new();
    for entry in statuses.iter() {
        let s = entry.status();
        let (letters, staged, unstaged) = status_letters(s);
        let p = entry.path().unwrap_or("<non-utf8>").to_string();
        let (index, worktree) = (
            letters.chars().next().unwrap_or(' ').to_string(),
            letters.chars().nth(1).unwrap_or(' ').to_string(),
        );
        out.push(FileStatus {
            path: p,
            index,
            worktree,
            staged,
            unstaged,
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

#[tauri::command(async)]
pub fn get_status(repository: String) -> Result<Vec<FileStatus>, String> {
    let path = PathBuf::from(&repository);
    let repo = open(&path)?;
    status_entries(&repo)
}

fn safe_join(workdir: &Path, path: &str) -> Result<PathBuf, String> {
    let rel = Path::new(path);
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("Invalid repository path".to_string());
    }
    Ok(workdir.join(rel))
}

fn blob_as_text(repo: &Repository, oid: Option<git2::Oid>) -> (bool, Option<String>) {
    let Some(blob) = oid.and_then(|o| repo.find_blob(o).ok()) else {
        return (false, None);
    };
    if blob.content().contains(&0) {
        return (true, None);
    }
    match std::str::from_utf8(blob.content()) {
        Ok(text) => (false, Some(text.to_string())),
        Err(_) => (true, None),
    }
}

#[tauri::command(async)]
pub fn get_conflict(path: String, repository: String) -> Result<ConflictFile, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let index = repo.index().map_err(err)?;
    let rel = Path::new(&path);

    let base_oid = index.get_path(rel, 1).map(|e| e.id);
    let ours_oid = index.get_path(rel, 2).map(|e| e.id);
    let theirs_oid = index.get_path(rel, 3).map(|e| e.id);
    if base_oid.is_none() && ours_oid.is_none() && theirs_oid.is_none() {
        return Err(format!("No conflict found for {path}"));
    }

    let (base_binary, base) = blob_as_text(&repo, base_oid);
    let (ours_binary, ours) = blob_as_text(&repo, ours_oid);
    let (theirs_binary, theirs) = blob_as_text(&repo, theirs_oid);
    let mut binary = base_binary || ours_binary || theirs_binary;

    let full = safe_join(repo.workdir().unwrap_or(&p), &path)?;
    let content = match std::fs::read(&full) {
        Ok(bytes) if bytes.contains(&0) => {
            binary = true;
            String::new()
        }
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                binary = true;
                String::new()
            }
        },
        Err(_) => String::new(),
    };

    Ok(ConflictFile {
        path,
        content,
        binary,
        ours,
        theirs,
        base,
        has_ours: ours_oid.is_some(),
        has_theirs: theirs_oid.is_some(),
        has_base: base_oid.is_some(),
    })
}

#[tauri::command(async)]
pub fn resolve_conflict(
    path: String,
    side: Option<String>,
    content: Option<String>,
    repository: String,
) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let workdir = repo.workdir().unwrap_or(&p);
    let full = safe_join(workdir, &path)?;
    let mut index = repo.index().map_err(err)?;

    if let Some(side) = side {
        let stage = match side.as_str() {
            "ours" => 2,
            "theirs" => 3,
            "base" => 1,
            other => return Err(format!("Unknown conflict side '{other}'")),
        };
        match index.get_path(Path::new(&path), stage) {
            Some(entry) => {
                let blob = repo.find_blob(entry.id).map_err(err)?;
                if let Some(parent) = full.parent() {
                    std::fs::create_dir_all(parent).map_err(err)?;
                }
                std::fs::write(&full, blob.content()).map_err(err)?;
                index.add_path(Path::new(&path)).map_err(err)?;
            }
            None => {
                // The chosen side does not have this file (delete/modify
                // conflict), so resolving it means deleting the path.
                if full.is_dir() {
                    std::fs::remove_dir_all(&full).map_err(err)?;
                } else if full.exists() {
                    std::fs::remove_file(&full).map_err(err)?;
                }
                index.remove_path(Path::new(&path)).map_err(err)?;
            }
        }
    } else {
        let content = content.ok_or("Missing conflict resolution content")?;
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).map_err(err)?;
        }
        std::fs::write(&full, content).map_err(err)?;
        index.add_path(Path::new(&path)).map_err(err)?;
    }

    // add_path usually resolves the conflict entries for this path; ignore the
    // returned error when they are already gone.
    let _ = index.conflict_remove(Path::new(&path));
    index.write().map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
pub fn abort_merge(repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    run_git(&p, &["merge", "--abort"])?;
    Ok(())
}

fn stage_path(repo: &Repository, path: &str) -> Result<(), String> {
    let mut index = repo.index().map_err(err)?;
    let full = repo.workdir().unwrap_or_else(|| Path::new(".")).join(path);
    if full.exists() {
        index.add_path(Path::new(path)).map_err(err)?;
    } else {
        index.remove_path(Path::new(path)).map_err(err)?;
    }
    index.write().map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
pub fn stage_file(path: String, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    stage_path(&repo, &path)
}

#[tauri::command(async)]
pub fn unstage_file(path: String, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let target = head.as_ref().map(|c| c.as_object());
    repo.reset_default(target, [Path::new(&path)])
        .map_err(|e| e.message().to_string())?;
    Ok(())
}

#[tauri::command(async)]
pub fn stage_all(repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let mut index = repo.index().map_err(err)?;
    index
        .add_all(["."], IndexAddOption::DEFAULT, None)
        .map_err(err)?;
    index.update_all(["."], None).map_err(err)?;
    index.write().map_err(err)?;
    Ok(())
}

#[tauri::command(async)]
pub fn unstage_all(repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let target = head.as_ref().map(|c| c.as_object());
    repo.reset_default(target, None::<&str>)
        .map_err(|e| e.message().to_string())?;
    Ok(())
}

#[tauri::command(async)]
pub fn discard_file(path: String, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;

    let status = repo.status_file(Path::new(&path)).map_err(err)?;
    if status.contains(Status::WT_NEW) {
        let full = repo.workdir().unwrap_or(&p).join(&path);
        if full.is_dir() {
            std::fs::remove_dir_all(&full).map_err(err)?;
        } else {
            std::fs::remove_file(&full).map_err(err)?;
        }
        return Ok(());
    }

    let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let target = head.as_ref().map(|c| c.as_object());
    repo.reset_default(target, [Path::new(&path)])
        .map_err(|e| e.message().to_string())?;
    let mut cb = CheckoutBuilder::new();
    cb.path(&path).force();
    repo.checkout_head(Some(&mut cb))
        .map_err(|e| e.message().to_string())?;
    Ok(())
}

#[tauri::command(async)]
pub fn commit(
    message: String,
    author_name: Option<String>,
    author_email: Option<String>,
    repository: String,
) -> Result<String, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    if message.trim().is_empty() {
        return Err("Commit message cannot be empty".to_string());
    }
    let mut index = repo.index().map_err(err)?;
    let tree_oid = index.write_tree().map_err(|_| {
        "Unable to write tree. Resolve all conflicts before committing.".to_string()
    })?;
    let tree = repo.find_tree(tree_oid).map_err(err)?;

    let sig = match (author_name, author_email) {
        (Some(n), Some(e)) if !n.trim().is_empty() && !e.trim().is_empty() => {
            git2::Signature::now(n.trim(), e.trim()).map_err(err)?
        }
        _ => repo
            .signature()
            .map_err(|_| "Git user.name / user.email are not configured".to_string())?,
    };

    let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());

    // A merge commit needs every entry from MERGE_HEAD as an additional parent.
    // Read it directly because libgit2 does not expose merge-head commits for
    // repository state; system git writes one SHA per line.
    let mut merge_parents: Vec<git2::Commit> = Vec::new();
    let merging = matches!(repo.state(), git2::RepositoryState::Merge);
    if merging && let Ok(text) = std::fs::read_to_string(repo.path().join("MERGE_HEAD")) {
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let Ok(oid) = git2::Oid::from_str(line) else {
                continue;
            };
            let Ok(commit) = repo.find_commit(oid) else {
                continue;
            };
            let already = parent.as_ref().map(|p| p.id()) == Some(commit.id())
                || merge_parents.iter().any(|p| p.id() == commit.id());
            if !already {
                merge_parents.push(commit);
            }
        }
    }

    let mut parents: Vec<&git2::Commit> = Vec::new();
    if let Some(parent) = &parent {
        parents.push(parent);
    }
    for commit in &merge_parents {
        parents.push(commit);
    }

    let oid = repo
        .commit(Some("HEAD"), &sig, &sig, &message, &tree, &parents)
        .map_err(|e| e.message().to_string())?;

    if merging {
        for file in ["MERGE_HEAD", "MERGE_MSG", "MERGE_MODE"] {
            let _ = std::fs::remove_file(repo.path().join(file));
        }
    }

    Ok(oid.to_string())
}

fn log_entries_for(
    repo: &Repository,
    limit: usize,
    skip: usize,
    rev: Option<&str>,
) -> Result<Vec<CommitInfo>, String> {
    let mut walk = repo.revwalk().map_err(err)?;
    match rev.map(str::trim).filter(|r| !r.is_empty()) {
        Some(rev) => {
            let commit = resolve_commit(repo, rev)?;
            walk.push(commit.id()).map_err(err)?;
        }
        None => {
            if walk.push_head().is_err() {
                return Ok(Vec::new());
            }
        }
    }
    walk.set_sorting(git2::Sort::TIME).map_err(err)?;

    let mut out = Vec::new();
    for oid in walk.skip(skip).take(limit) {
        let oid = oid.map_err(err)?;
        let commit = repo.find_commit(oid).map_err(err)?;
        out.push(commit_info(oid, &commit));
    }
    Ok(out)
}

fn log_entries(repo: &Repository, limit: usize, skip: usize) -> Result<Vec<CommitInfo>, String> {
    log_entries_for(repo, limit, skip, None)
}

#[tauri::command(async)]
pub fn get_log(
    limit: Option<usize>,
    skip: Option<usize>,
    rev: Option<String>,
    repository: String,
) -> Result<Vec<CommitInfo>, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    log_entries_for(
        &repo,
        limit.unwrap_or(200),
        skip.unwrap_or(0),
        rev.as_deref(),
    )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchComparison {
    base: String,
    head: String,
    base_oid: String,
    head_oid: String,
    ahead: usize,
    behind: usize,
    commits: Vec<CommitInfo>,
}

#[tauri::command(async)]
pub fn compare_branches(
    base: String,
    head: String,
    limit: Option<usize>,
    repository: String,
) -> Result<BranchComparison, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let base_commit = resolve_commit(&repo, &base)?;
    let head_commit = resolve_commit(&repo, &head)?;
    let (ahead, behind) = repo
        .graph_ahead_behind(head_commit.id(), base_commit.id())
        .unwrap_or((0, 0));

    let mut walk = repo.revwalk().map_err(err)?;
    walk.push(head_commit.id()).map_err(err)?;
    walk.hide(base_commit.id()).map_err(err)?;
    walk.set_sorting(git2::Sort::TIME).map_err(err)?;

    let mut commits = Vec::new();
    for oid in walk.take(limit.unwrap_or(200)) {
        let oid = oid.map_err(err)?;
        let commit = repo.find_commit(oid).map_err(err)?;
        commits.push(commit_info(oid, &commit));
    }

    Ok(BranchComparison {
        base,
        head,
        base_oid: base_commit.id().to_string(),
        head_oid: head_commit.id().to_string(),
        ahead,
        behind,
        commits,
    })
}

fn diff_to_string(repo: &Repository, diff: git2::Diff) -> Result<String, String> {
    let _ = repo;
    let mut text = String::new();
    diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
        let origin = line.origin();
        if matches!(origin, '+' | '-' | ' ' | '=') {
            text.push(origin);
        }
        text.push_str(&String::from_utf8_lossy(line.content()));
        true
    })
    .map_err(err)?;
    Ok(text)
}

#[tauri::command(async)]
pub fn get_worktree_diff(
    path: Option<String>,
    staged: bool,
    repository: String,
) -> Result<String, String> {
    let repo_root = PathBuf::from(&repository);
    let repo = open(&repo_root)?;
    let mut opts = DiffOptions::new();
    opts.include_typechange(true)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);
    if let Some(path) = &path {
        opts.pathspec(path);
    }

    let diff = if staged {
        let head = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        repo.diff_tree_to_index(head.as_ref(), None, Some(&mut opts))
    } else {
        repo.diff_index_to_workdir(None, Some(&mut opts))
    }
    .map_err(err)?;

    diff_to_string(&repo, diff)
}

#[tauri::command(async)]
pub fn get_commit_diff(rev: String, repository: String) -> Result<String, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let commit = resolve_commit(&repo, &rev)?;
    let tree = commit.tree().map_err(err)?;
    let parent_tree = if commit.parent_count() > 0 {
        commit.parent(0).ok().and_then(|p| p.tree().ok())
    } else {
        None
    };
    let diff = repo
        .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
        .map_err(err)?;
    diff_to_string(&repo, diff)
}

fn branch_entries(repo: &Repository) -> Result<Vec<BranchInfo>, String> {
    let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let head_ancestors = head.as_ref().map(|h| reachable_set(repo, h.id()));
    let mut out = Vec::new();
    for item in repo.branches(None).map_err(err)? {
        let (branch, btype) = item.map_err(err)?;
        let is_remote = btype == BranchType::Remote;
        let name = branch.name().ok().flatten().unwrap_or("").to_string();
        if name.is_empty() || (is_remote && name.ends_with("/HEAD")) {
            continue;
        }
        let merged = if is_remote {
            false
        } else {
            match (&head, &head_ancestors, branch.get().peel_to_commit().ok()) {
                (Some(h), Some(ancestors), Some(tip)) => {
                    h.id() == tip.id() || ancestors.contains(&tip.id())
                }
                _ => false,
            }
        };
        let upstream_branch = branch.upstream().ok();
        let upstream = upstream_branch
            .as_ref()
            .and_then(|u| u.name().ok().flatten().map(String::from));
        let (ahead, behind) = if is_remote {
            (0, 0)
        } else {
            match (
                branch.get().target(),
                upstream_branch.as_ref().and_then(|u| u.get().target()),
            ) {
                (Some(local), Some(remote)) => {
                    repo.graph_ahead_behind(local, remote).unwrap_or((0, 0))
                }
                _ => (0, 0),
            }
        };
        out.push(BranchInfo {
            name,
            is_head: branch.is_head(),
            is_remote,
            merged,
            upstream,
            ahead,
            behind,
            target: branch.get().target().map(|o| o.to_string()),
        });
    }
    out.sort_by(|a, b| (a.is_remote, &a.name).cmp(&(b.is_remote, &b.name)));
    Ok(out)
}

#[tauri::command(async)]
pub fn list_branches(repository: String) -> Result<Vec<BranchInfo>, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    branch_entries(&repo)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchGraphNode {
    name: String,
    is_head: bool,
    is_remote: bool,
    tip: String,
    tip_short: String,
    /// Branch this one was forked from (its "parent"), if determinable.
    parent: Option<String>,
    /// Branches this branch has been merged into.
    merges_into: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchGraph {
    nodes: Vec<BranchGraphNode>,
    head: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    repo: RepoInfo,
    status: Vec<FileStatus>,
    log: Vec<CommitInfo>,
    branches: Vec<BranchInfo>,
    graph: BranchGraph,
    remotes: Vec<RemoteInfo>,
    tags: Vec<TagInfo>,
    stashes: Vec<StashInfo>,
    user: UserConfig,
}

fn reachable_set(repo: &Repository, tip: git2::Oid) -> HashSet<git2::Oid> {
    let mut set = HashSet::new();
    if let Ok(mut walk) = repo.revwalk()
        && walk.push(tip).is_ok()
    {
        for oid in walk.flatten() {
            set.insert(oid);
        }
    }
    set
}

fn branch_graph(repo: &Repository, include_remote: bool) -> Result<BranchGraph, String> {
    struct Br {
        name: String,
        is_head: bool,
        is_remote: bool,
        tip: git2::Oid,
    }

    let mut branches: Vec<Br> = Vec::new();
    for item in repo.branches(None).map_err(err)? {
        let (branch, btype) = item.map_err(err)?;
        let is_remote = btype == BranchType::Remote;
        if is_remote && !include_remote {
            continue;
        }
        let name = match branch.name().ok().flatten() {
            Some(n) => n.to_string(),
            None => continue,
        };
        if is_remote && name.ends_with("/HEAD") {
            continue;
        }
        let tip = match branch.get().target() {
            Some(t) => t,
            None => continue,
        };
        branches.push(Br {
            name,
            is_head: branch.is_head(),
            is_remote,
            tip,
        });
    }

    let (head_name, _, _) = current_branch(repo);

    // First-parent chain and full ancestor set of each branch, used to tell
    // "merged into" apart from a plain linear continuation. Sets are shared
    // between branches that point at the same commit.
    let mut first_parent: Vec<HashSet<git2::Oid>> = Vec::new();
    let mut first_parent_index: HashMap<git2::Oid, usize> = HashMap::new();
    let mut branch_first_parent: Vec<usize> = Vec::with_capacity(branches.len());
    let mut ancestors: Vec<HashSet<git2::Oid>> = Vec::new();
    let mut ancestors_index: HashMap<git2::Oid, usize> = HashMap::new();
    let mut branch_ancestors: Vec<usize> = Vec::with_capacity(branches.len());

    for b in &branches {
        let fp = *first_parent_index.entry(b.tip).or_insert_with(|| {
            let mut set = HashSet::new();
            let mut cur = repo.find_commit(b.tip).ok();
            while let Some(c) = cur {
                if !set.insert(c.id()) {
                    break;
                }
                cur = if c.parent_count() > 0 {
                    c.parent(0).ok()
                } else {
                    None
                };
            }
            first_parent.push(set);
            first_parent.len() - 1
        });
        branch_first_parent.push(fp);

        let anc = *ancestors_index.entry(b.tip).or_insert_with(|| {
            ancestors.push(reachable_set(repo, b.tip));
            ancestors.len() - 1
        });
        branch_ancestors.push(anc);
    }

    let mut nodes: Vec<BranchGraphNode> = Vec::with_capacity(branches.len());
    for (i, b) in branches.iter().enumerate() {
        // Parent: the branch whose line most recently joins B's own first-parent
        // line. Handles linear descendants, forks from a since-advanced branch,
        // and forks from a branch that later merged B back in.
        let mut parent: Option<(String, i64)> = None;
        for (j, a) in branches.iter().enumerate() {
            if i == j || a.tip == b.tip {
                continue;
            }
            let a_is_ancestor = ancestors[branch_ancestors[i]].contains(&a.tip);
            let b_is_ancestor = ancestors[branch_ancestors[j]].contains(&b.tip);

            let shared: Option<git2::Oid> = if a_is_ancestor {
                // A's tip is in B's history: a real ancestor only if it is on
                // B's first-parent line, otherwise A was merged into B.
                if first_parent[branch_first_parent[i]].contains(&a.tip) {
                    Some(a.tip)
                } else {
                    None
                }
            } else if b_is_ancestor {
                // A contains B (e.g. B was merged into A). Find the point on
                // A's first-parent line where B originally forked off.
                let mut cur = repo.find_commit(a.tip).ok();
                let mut found = None;
                while let Some(c) = cur {
                    if c.id() == b.tip || ancestors[branch_ancestors[i]].contains(&c.id()) {
                        found = Some(c.id());
                        break;
                    }
                    cur = if c.parent_count() > 0 {
                        c.parent(0).ok()
                    } else {
                        None
                    };
                }
                match found {
                    Some(sp) if sp != b.tip => Some(sp),
                    _ => None,
                }
            } else {
                // Divergent branches: they forked at their merge-base.
                match repo.merge_base(a.tip, b.tip) {
                    Ok(mb) if first_parent[branch_first_parent[i]].contains(&mb) => Some(mb),
                    _ => None,
                }
            };

            if let Some(sp) = shared {
                let t = repo
                    .find_commit(sp)
                    .map(|c| c.time().seconds())
                    .unwrap_or(0);
                match &parent {
                    Some((_, pt)) if *pt >= t => {}
                    _ => parent = Some((a.name.clone(), t)),
                }
            }
        }
        let mut parent_name = parent.map(|(n, _)| n);

        // Break 2-cycles: if A chose B as its parent too, keep only the link to
        // the branch with the older tip (the likely base branch).
        if let Some(pname) = &parent_name
            && let Some(pj) = branches.iter().position(|x| &x.name == pname)
            && pj != i
        {
            let p_time = repo
                .find_commit(branches[pj].tip)
                .map(|c| c.time().seconds())
                .unwrap_or(0);
            let b_time = repo
                .find_commit(b.tip)
                .map(|c| c.time().seconds())
                .unwrap_or(0);
            let b_is_ancestor_p = ancestors[branch_ancestors[i]].contains(&branches[pj].tip);
            if !b_is_ancestor_p && b_time > p_time {
                // B's tip is newer; assume the other branch is the base,
                // so drop this link.
                parent_name = None;
            }
        }

        // Merges: branch C contains this branch's tip through a merge commit
        // (i.e. reachable, but not on C's first-parent line). Only report direct
        // merges, not ones already folded into C via an earlier merge.
        let mut merges_into = Vec::new();
        for (j, c) in branches.iter().enumerate() {
            if i == j || c.tip == b.tip {
                continue;
            }
            if first_parent[branch_first_parent[j]].contains(&b.tip) {
                continue;
            }
            if !ancestors[branch_ancestors[j]].contains(&b.tip) {
                continue;
            }
            // If B is already in C's first-parent line, this is a transitive merge.
            let c_first_parent = repo.find_commit(c.tip).ok().and_then(|cc| {
                if cc.parent_count() > 0 {
                    cc.parent(0).ok()
                } else {
                    None
                }
            });
            if let Some(fp) = &c_first_parent
                && repo.graph_descendant_of(fp.id(), b.tip).unwrap_or(false)
            {
                continue;
            }
            merges_into.push(c.name.clone());
        }

        nodes.push(BranchGraphNode {
            name: b.name.clone(),
            is_head: b.is_head,
            is_remote: b.is_remote,
            tip: b.tip.to_string(),
            tip_short: short(b.tip),
            parent: parent_name,
            merges_into,
        });
    }

    Ok(BranchGraph {
        nodes,
        head: head_name,
    })
}

#[tauri::command(async)]
pub fn get_branch_graph(repository: String, include_remote: bool) -> Result<BranchGraph, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    branch_graph(&repo, include_remote)
}

#[tauri::command(async)]
pub fn create_branch(name: String, checkout: bool, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let head = repo
        .head()
        .and_then(|h| h.peel_to_commit())
        .map_err(|_| "Cannot create a branch before the first commit".to_string())?;
    repo.branch(&name, &head, false)
        .map_err(|e| e.message().to_string())?;
    if checkout {
        checkout_branch_impl(&repo, &name)?;
    }
    Ok(())
}

#[tauri::command(async)]
pub fn delete_branch(name: String, force: bool, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    if force {
        let refname = format!("refs/heads/{name}");
        let mut reference = repo
            .find_reference(&refname)
            .map_err(|e| e.message().to_string())?;
        reference.delete().map_err(|e| e.message().to_string())?;
    } else {
        let head = repo
            .head()
            .and_then(|h| h.peel_to_commit())
            .map(|c| c.id())
            .map_err(|_| "Cannot delete a branch without a HEAD commit".to_string())?;
        let mut branch = repo
            .find_branch(&name, BranchType::Local)
            .map_err(|e| e.message().to_string())?;
        let tip = branch
            .get()
            .peel_to_commit()
            .map_err(|e| e.message().to_string())?
            .id();
        if tip != head && !repo.graph_descendant_of(head, tip).unwrap_or(false) {
            return Err(format!(
                "Branch \"{name}\" has unmerged commits. Force delete it to discard them."
            ));
        }
        branch.delete().map_err(|e| e.message().to_string())?;
    }
    Ok(())
}

fn checkout_branch_impl(repo: &Repository, name: &str) -> Result<(), String> {
    // Local branch: check it out directly.
    if repo.find_branch(name, BranchType::Local).is_ok() {
        return do_checkout(repo, name);
    }

    // Remote-tracking branch (e.g. "origin/feature"): create a local branch
    // that tracks it, then check that out.
    if repo.find_branch(name, BranchType::Remote).is_ok()
        && let Some((_, short)) = name.split_once('/')
    {
        if repo.find_branch(short, BranchType::Local).is_err() {
            let remote = repo
                .find_branch(name, BranchType::Remote)
                .map_err(|e| e.message().to_string())?;
            let commit = remote
                .get()
                .peel_to_commit()
                .map_err(|e| e.message().to_string())?;
            let mut local = repo
                .branch(short, &commit, false)
                .map_err(|e| e.message().to_string())?;
            local
                .set_upstream(Some(name))
                .map_err(|e| e.message().to_string())?;
        }
        return do_checkout(repo, short);
    }

    do_checkout(repo, name)
}

fn do_checkout(repo: &Repository, name: &str) -> Result<(), String> {
    let (object, reference) = repo
        .revparse_ext(name)
        .map_err(|e| e.message().to_string())?;
    let mut cb = CheckoutBuilder::new();
    cb.safe();
    repo.checkout_tree(&object, Some(&mut cb))
        .map_err(|e| e.message().to_string())?;
    match reference {
        Some(r) => {
            let refname = r.name().ok_or("invalid reference name")?.to_string();
            repo.set_head(&refname)
                .map_err(|e| e.message().to_string())?;
        }
        None => {
            let oid = object.id();
            repo.set_head_detached(oid)
                .map_err(|e| e.message().to_string())?;
        }
    }
    Ok(())
}

#[tauri::command(async)]
pub fn checkout_branch(name: String, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    checkout_branch_impl(&repo, &name)
}

#[tauri::command(async)]
pub fn merge_branch(name: String, repository: String) -> Result<String, String> {
    let p = PathBuf::from(&repository);
    let out = Command::new("git")
        .current_dir(&p)
        .args(["merge", "--no-edit", &name])
        .output()
        .map_err(|e| format!("Failed to run git: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(format!("{stdout}{stderr}").trim().to_string())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergePreview {
    /// Commits reachable from the branch but not HEAD — what merging would land.
    commits_from_branch: usize,
    /// Commits reachable from HEAD but not the branch.
    commits_on_head: usize,
}

fn merge_preview(repo: &Repository, name: &str) -> Result<MergePreview, String> {
    let branch = repo
        .find_branch(name, BranchType::Local)
        .map_err(|e| e.message().to_string())?;
    let branch_oid = branch
        .get()
        .target()
        .ok_or_else(|| format!("Branch {name} has no target"))?;
    let head_oid = repo
        .head()
        .ok()
        .and_then(|h| h.target())
        .ok_or_else(|| "The current branch has no commits yet".to_string())?;
    let (on_head, from_branch) = repo
        .graph_ahead_behind(head_oid, branch_oid)
        .map_err(|e| e.message().to_string())?;
    Ok(MergePreview {
        commits_from_branch: from_branch,
        commits_on_head: on_head,
    })
}

#[tauri::command(async)]
pub fn get_merge_preview(name: String, repository: String) -> Result<MergePreview, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    merge_preview(&repo, &name)
}

fn remote_entries(repo: &Repository) -> Result<Vec<RemoteInfo>, String> {
    let remotes = repo.remotes().map_err(err)?;
    let mut out = Vec::new();
    for name in remotes.iter().flatten() {
        let url = repo
            .find_remote(name)
            .ok()
            .and_then(|r| r.url().map(String::from))
            .unwrap_or_default();
        out.push(RemoteInfo {
            name: name.to_string(),
            url,
        });
    }
    Ok(out)
}

#[tauri::command(async)]
pub fn list_remotes(repository: String) -> Result<Vec<RemoteInfo>, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    remote_entries(&repo)
}

#[tauri::command(async)]
pub fn add_remote(name: String, url: String, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    repo.remote(&name, &url)
        .map_err(|e| e.message().to_string())?;
    Ok(())
}

#[tauri::command(async)]
pub fn remove_remote(name: String, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    repo.remote_delete(&name)
        .map_err(|e| e.message().to_string())
}

fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to run git: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if out.status.success() {
        Ok(format!("{stdout}{stderr}").trim().to_string())
    } else {
        Err(format!("{stdout}{stderr}").trim().to_string())
    }
}

/// Runs a git network command while streaming its stderr progress to the UI.
/// Git separates progress updates with `\r`, so lines are split on both `\r`
/// and `\n`; percentage lines are sent as progress but omitted from the result.
fn run_git_streaming(
    dir: &Path,
    args: &[&str],
    app: &AppHandle,
    operation: &str,
) -> Result<String, String> {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to run git: {e}"))?;

    let stdout_thread = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        })
    });

    let mut output = String::new();
    if let Some(stderr) = child.stderr.take() {
        let mut reader = BufReader::new(stderr);
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            match reader.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {
                    if byte[0] == b'\r' || byte[0] == b'\n' {
                        if !line.is_empty() {
                            let text = String::from_utf8_lossy(&line).trim().to_string();
                            line.clear();
                            if !text.is_empty() {
                                let _ = app.emit(
                                    "git-progress",
                                    GitProgress {
                                        operation: operation.to_string(),
                                        line: text.clone(),
                                    },
                                );
                                if !text.contains('%') {
                                    output.push_str(&text);
                                    output.push('\n');
                                }
                            }
                        }
                    } else {
                        line.push(byte[0]);
                    }
                }
                Err(_) => break,
            }
        }
        if !line.is_empty() {
            let text = String::from_utf8_lossy(&line).trim().to_string();
            if !text.is_empty() {
                let _ = app.emit(
                    "git-progress",
                    GitProgress {
                        operation: operation.to_string(),
                        line: text.clone(),
                    },
                );
                if !text.contains('%') {
                    output.push_str(&text);
                    output.push('\n');
                }
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed to wait for git: {e}"))?;
    let stdout = stdout_thread
        .and_then(|h| h.join().ok())
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default();

    if status.success() {
        Ok(format!("{stdout}{output}").trim().to_string())
    } else {
        Err(format!("{stdout}{output}").trim().to_string())
    }
}

#[tauri::command(async)]
pub fn fetch(app: AppHandle, remote: Option<String>, repository: String) -> Result<String, String> {
    let p = PathBuf::from(&repository);
    let remote = remote.unwrap_or_else(|| "--all".to_string());
    run_git_streaming(&p, &["fetch", &remote, "--prune"], &app, "fetch")
}

#[tauri::command(async)]
pub fn pull(
    app: AppHandle,
    remote: Option<String>,
    branch: Option<String>,
    repository: String,
) -> Result<String, String> {
    let p = PathBuf::from(&repository);
    let mut args: Vec<String> = vec!["pull".to_string(), "--prune".to_string()];
    if let Some(r) = remote
        && !r.is_empty()
    {
        args.push(r);
        if let Some(b) = branch
            && !b.is_empty()
        {
            args.push(b);
        }
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git_streaming(&p, &refs, &app, "pull")
}

#[tauri::command(async)]
pub fn push(
    app: AppHandle,
    remote: Option<String>,
    branch: Option<String>,
    set_upstream: bool,
    repository: String,
) -> Result<String, String> {
    let p = PathBuf::from(&repository);
    let mut args: Vec<String> = vec!["push".to_string()];
    if set_upstream {
        args.push("-u".to_string());
    }
    let remote = remote.unwrap_or_else(|| "origin".to_string());
    args.push(remote);
    if let Some(b) = branch
        && !b.is_empty()
    {
        args.push(b);
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git_streaming(&p, &refs, &app, "push")
}

fn tag_entries(repo: &Repository) -> Result<Vec<TagInfo>, String> {
    let mut out = Vec::new();
    repo.tag_foreach(|oid, name| {
        let name = String::from_utf8_lossy(name).to_string();
        if let Some(tag_name) = name.strip_prefix("refs/tags/") {
            if tag_name.ends_with("^{}") {
                return true;
            }
            let (message, annotated) = match repo.find_tag(oid) {
                Ok(tag) => (tag.message().unwrap_or("").trim().to_string(), true),
                Err(_) => (String::new(), false),
            };
            let target = repo
                .find_object(oid, None)
                .ok()
                .and_then(|o| o.peel_to_commit().ok())
                .map(|c| c.id().to_string())
                .unwrap_or_else(|| oid.to_string());
            out.push(TagInfo {
                name: tag_name.to_string(),
                target,
                message,
                annotated,
            });
        }
        true
    })
    .map_err(err)?;
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[tauri::command(async)]
pub fn list_tags(repository: String) -> Result<Vec<TagInfo>, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    tag_entries(&repo)
}

#[tauri::command(async)]
pub fn create_tag(
    name: String,
    message: Option<String>,
    target: Option<String>,
    repository: String,
) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    let obj = match target {
        Some(t) if !t.trim().is_empty() => {
            let t = t.trim();
            match git2::Oid::from_str(t) {
                Ok(oid) => repo.find_object(oid, None).map_err(err)?,
                Err(_) => repo
                    .revparse_single(t)
                    .map_err(|e| e.message().to_string())?,
            }
        }
        _ => repo
            .head()
            .and_then(|h| h.peel_to_commit())
            .map(|c| c.into_object())
            .map_err(|_| "No commit to tag".to_string())?,
    };
    match message {
        Some(m) if !m.trim().is_empty() => {
            let sig = repo.signature().map_err(err)?;
            repo.tag(&name, &obj, &sig, &m, false)
                .map_err(|e| e.message().to_string())?;
        }
        _ => {
            repo.tag_lightweight(&name, &obj, false)
                .map_err(|e| e.message().to_string())?;
        }
    }
    Ok(())
}

#[tauri::command(async)]
pub fn delete_tag(name: String, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    repo.tag_delete(&name).map_err(|e| e.message().to_string())
}

fn stash_entries(repo: &mut Repository) -> Result<Vec<StashInfo>, String> {
    let mut out = Vec::new();
    repo.stash_foreach(|index, message, oid| {
        out.push(StashInfo {
            index,
            message: message.to_string(),
            oid: oid.to_string(),
        });
        true
    })
    .map_err(err)?;
    Ok(out)
}

#[tauri::command(async)]
pub fn list_stashes(repository: String) -> Result<Vec<StashInfo>, String> {
    let p = PathBuf::from(&repository);
    let mut repo = open(&p)?;
    stash_entries(&mut repo)
}

#[tauri::command(async)]
pub fn create_stash(message: Option<String>, repository: String) -> Result<String, String> {
    let p = PathBuf::from(&repository);
    let mut repo = open(&p)?;
    let sig = repo
        .signature()
        .map_err(|_| "Git user.name / user.email are not configured".to_string())?;
    let msg = message.unwrap_or_default();
    let oid = repo
        .stash_save(&sig, &msg, Some(git2::StashFlags::INCLUDE_UNTRACKED))
        .map_err(|e| e.message().to_string())?;
    Ok(oid.to_string())
}

#[tauri::command(async)]
pub fn apply_stash(index: usize, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let mut repo = open(&p)?;
    repo.stash_apply(index, None)
        .map_err(|e| e.message().to_string())
}

#[tauri::command(async)]
pub fn pop_stash(index: usize, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let mut repo = open(&p)?;
    repo.stash_pop(index, None)
        .map_err(|e| e.message().to_string())
}

#[tauri::command(async)]
pub fn drop_stash(index: usize, repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let mut repo = open(&p)?;
    repo.stash_drop(index).map_err(|e| e.message().to_string())
}

fn user_config(repo: &Repository) -> Result<UserConfig, String> {
    let cfg = repo.config().map_err(err)?;
    Ok(UserConfig {
        name: cfg.get_string("user.name").unwrap_or_default(),
        email: cfg.get_string("user.email").unwrap_or_default(),
    })
}

#[tauri::command(async)]
pub fn get_user_config(repository: String) -> Result<UserConfig, String> {
    let p = PathBuf::from(&repository);
    let repo = open(&p)?;
    user_config(&repo)
}

#[tauri::command(async)]
pub fn set_user_config(
    name: String,
    email: String,
    global: bool,
    repository: String,
) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    let scope = if global { "--global" } else { "--local" };
    if !name.trim().is_empty() {
        run_git(&p, &["config", scope, "user.name", name.trim()])?;
    }
    if !email.trim().is_empty() {
        run_git(&p, &["config", scope, "user.email", email.trim()])?;
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn in_path(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn split_command(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .map(|part| part.trim_matches('"').to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn desktop_exec(id: &str) -> Option<Vec<String>> {
    let mut dirs = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(data_home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    if let Ok(data_dirs) = std::env::var("XDG_DATA_DIRS") {
        for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
            dirs.push(PathBuf::from(dir).join("applications"));
        }
    } else {
        dirs.push(PathBuf::from("/usr/local/share/applications"));
        dirs.push(PathBuf::from("/usr/share/applications"));
    }

    for dir in dirs {
        let Ok(text) = std::fs::read_to_string(dir.join(id)) else {
            continue;
        };
        for line in text.lines() {
            let Some(exec) = line.strip_prefix("Exec=") else {
                continue;
            };
            let parts: Vec<String> = split_command(exec)
                .into_iter()
                .filter(|part| !part.starts_with('%'))
                .collect();
            if let Some((program, args)) = parts.split_first() {
                return Some(
                    std::iter::once(program.clone())
                        .chain(args.iter().cloned())
                        .collect(),
                );
            }
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn xfce_terminal(home: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(home.join(".config/xfce4/helpers.rc")).ok()?;
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix("TerminalEmulator="))?
        .trim();
    if value.is_empty() {
        return None;
    }
    if value.ends_with(".desktop")
        && let Some(parts) = desktop_exec(value)
    {
        return Some(parts);
    }
    let parts = split_command(value);
    (!parts.is_empty()).then_some(parts)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn kde_terminal(home: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(home.join(".config/kdeglobals")).ok()?;
    let mut in_general = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_general = line == "[General]";
            continue;
        }
        if in_general && let Some(value) = line.strip_prefix("TerminalApplication=") {
            let parts = split_command(value.trim());
            if !parts.is_empty() {
                return Some(parts);
            }
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn gio_terminal() -> Option<Vec<String>> {
    let output = Command::new("gio")
        .args(["mime", "x-scheme-handler/terminal"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if id.is_empty() {
        return None;
    }
    desktop_exec(&id)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn xdg_terminals_list(home: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(home.join(".config/xdg-terminals.list")).ok()?;
    let id = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))?;
    desktop_exec(id)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn configured_terminal() -> Option<Vec<String>> {
    if let Ok(term) = std::env::var("TERMINAL") {
        let parts = split_command(term.trim());
        if !parts.is_empty() {
            return Some(parts);
        }
    }

    let home = std::env::var_os("HOME").map(PathBuf::from);

    if let Some(parts) = home.as_deref().and_then(xfce_terminal) {
        return Some(parts);
    }
    if let Some(parts) = home.as_deref().and_then(kde_terminal) {
        return Some(parts);
    }
    if let Some(parts) = gio_terminal() {
        return Some(parts);
    }
    if let Some(parts) = home.as_deref().and_then(xdg_terminals_list) {
        return Some(parts);
    }
    if in_path("xdg-terminal-exec") {
        return Some(vec!["xdg-terminal-exec".to_string()]);
    }

    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn terminal_candidates() -> Vec<Vec<String>> {
    let mut candidates: Vec<Vec<String>> = Vec::new();
    if let Some(parts) = configured_terminal() {
        candidates.push(parts);
    }
    let known: &[&[&str]] = &[
        &["x-terminal-emulator"],
        &["gnome-terminal"],
        &["konsole"],
        &["xfce4-terminal"],
        &["kitty"],
        &["alacritty"],
        &["wezterm", "start"],
        &["foot"],
        &["tilix"],
        &["terminator"],
        &["xterm"],
    ];
    for command in known {
        candidates.push(command.iter().map(|part| part.to_string()).collect());
    }
    candidates
}

/// Builds a terminal argv that runs `command` and keeps the window open.
#[cfg(all(unix, not(target_os = "macos")))]
fn terminal_command_argv(parts: &[String], command: &str) -> Vec<String> {
    let program = parts
        .first()
        .map(|part| part.rsplit('/').next().unwrap_or(part))
        .unwrap_or_default();
    let script = format!(
        "{command}\nstatus=$?\nprintf '\\n[open action exited with status %s]\\n' \"$status\"\nexec \"${{SHELL:-sh}}\""
    );

    let mut argv = parts.to_vec();
    let prefix: &[&str] = match program {
        "gnome-terminal" | "kgx" | "wezterm" => &["--"],
        "xfce4-terminal" | "tilix" | "terminator" => &["-x"],
        "kitty" | "foot" | "xdg-terminal-exec" => &[],
        _ => &["-e"],
    };
    if program == "wezterm" && !argv.iter().any(|arg| arg == "start") {
        argv.push("start".to_string());
    }
    argv.extend(prefix.iter().map(|part| part.to_string()));
    argv.push("sh".to_string());
    argv.push("-c".to_string());
    argv.push(script);
    argv
}

#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_in_terminal(dir: &Path, command: &str) -> Result<(), String> {
    let mut last_error = None;
    for parts in terminal_candidates() {
        if parts.is_empty() {
            continue;
        }
        let argv = terminal_command_argv(&parts, command);
        let Some((program, args)) = argv.split_first() else {
            continue;
        };
        match Command::new(program).args(args).current_dir(dir).spawn() {
            Ok(_) => return Ok(()),
            Err(e) => last_error = Some(e),
        }
    }
    Err(match last_error {
        Some(e) => format!("Could not open a terminal: {e}"),
        None => "No terminal emulator found".to_string(),
    })
}

#[cfg(target_os = "macos")]
fn spawn_in_terminal(dir: &Path, command: &str) -> Result<(), String> {
    let dir = dir.to_string_lossy();
    let script = format!(
        "cd '{}' && {command}; exec \"${{SHELL:-/bin/zsh}}\"",
        dir.replace('\'', "'\\''")
    );
    let escaped = script.replace('\\', "\\\\").replace('"', "\\\"");
    Command::new("osascript")
        .args([
            "-e",
            &format!("tell application \"Terminal\" to do script \"{escaped}\""),
        ])
        .spawn()
        .map_err(|e| format!("Could not open Terminal: {e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn spawn_in_terminal(dir: &Path, command: &str) -> Result<(), String> {
    Command::new("cmd")
        .args(["/C", "start", "", "cmd", "/K", command])
        .current_dir(dir)
        .spawn()
        .map_err(|e| format!("Could not open a terminal: {e}"))?;
    Ok(())
}

#[tauri::command(async)]
pub fn open_terminal(repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    if !p.is_dir() {
        return Err(format!("Repository folder not found: {}", repository));
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-a")
            .arg("Terminal")
            .arg(&p)
            .spawn()
            .map_err(|e| format!("Could not open Terminal: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", "cmd"])
            .current_dir(&p)
            .spawn()
            .map_err(|e| format!("Could not open a terminal: {e}"))?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut last_error = None;
        for command in terminal_candidates() {
            let Some((program, args)) = command.split_first() else {
                continue;
            };
            match Command::new(program).args(args).current_dir(&p).spawn() {
                Ok(_) => return Ok(()),
                Err(e) => last_error = Some(e),
            }
        }
        Err(match last_error {
            Some(e) => format!("Could not open a terminal: {e}"),
            None => "No terminal emulator found".to_string(),
        })
    }
}

#[tauri::command(async)]
pub fn open_file_manager(repository: String) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    if !p.is_dir() {
        return Err(format!("Repository folder not found: {}", repository));
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&p)
            .spawn()
            .map_err(|e| format!("Could not open Finder: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(&p)
            .spawn()
            .map_err(|e| format!("Could not open File Explorer: {e}"))?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let known: &[&[&str]] = &[
            &["xdg-open"],
            &["gio", "open"],
            &["nautilus"],
            &["dolphin"],
            &["thunar"],
            &["nemo"],
            &["pcmanfm"],
        ];

        let mut last_error = None;
        for command in known {
            let Some((program, args)) = command.split_first() else {
                continue;
            };
            match Command::new(program).args(args).arg(&p).spawn() {
                Ok(_) => return Ok(()),
                Err(e) => last_error = Some(e),
            }
        }
        Err(match last_error {
            Some(e) => format!("Could not open a file manager: {e}"),
            None => "No file manager found".to_string(),
        })
    }
}

#[tauri::command(async)]
pub fn run_open_action(
    repository: String,
    command: String,
    in_terminal: bool,
) -> Result<(), String> {
    let p = PathBuf::from(&repository);
    if !p.is_dir() {
        return Err(format!("Repository folder not found: {}", repository));
    }
    let cmd = command.trim();
    if cmd.is_empty() {
        return Err("The open action command is empty".to_string());
    }

    if in_terminal {
        return spawn_in_terminal(&p, cmd);
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", cmd])
            .current_dir(&p)
            .spawn()
            .map_err(|e| format!("Could not run open action: {e}"))?;
    }

    #[cfg(not(target_os = "windows"))]
    {
        Command::new("sh")
            .args(["-c", cmd])
            .current_dir(&p)
            .spawn()
            .map_err(|e| format!("Could not run open action: {e}"))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TestRepo {
        path: PathBuf,
        repo: Repository,
    }

    impl Drop for TestRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn init() -> TestRepo {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("gitweft-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let repo = Repository::init(&path).unwrap();
        {
            let mut cfg = repo.config().unwrap();
            cfg.set_str("user.name", "Test").unwrap();
            cfg.set_str("user.email", "test@example.com").unwrap();
        }
        TestRepo { path, repo }
    }

    fn commit_file(repo: &Repository, name: &str, content: &str) -> git2::Oid {
        let path = repo.workdir().unwrap().join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, content).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(name)).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = repo.signature().unwrap();
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, "commit", &tree, &parents)
            .unwrap()
    }

    fn default_branch(repo: &Repository) -> String {
        repo.head().unwrap().shorthand().unwrap().to_string()
    }

    fn setup_conflict() -> TestRepo {
        let t = init();
        commit_file(&t.repo, "a.txt", "base\n");
        let main = default_branch(&t.repo);
        {
            let head = t.repo.head().unwrap().peel_to_commit().unwrap();
            t.repo.branch("feature", &head, false).unwrap();
        }
        t.repo.set_head("refs/heads/feature").unwrap();
        commit_file(&t.repo, "a.txt", "theirs\n");
        t.repo.set_head(&format!("refs/heads/{main}")).unwrap();
        commit_file(&t.repo, "a.txt", "ours\n");

        let path = t.path.to_string_lossy().to_string();
        assert!(merge_branch("feature".into(), path).is_err());
        t
    }

    #[test]
    fn merge_preview_counts_side_commits() {
        let t = init();
        commit_file(&t.repo, "a.txt", "one");
        let main = default_branch(&t.repo);
        {
            let head = t.repo.head().unwrap().peel_to_commit().unwrap();
            t.repo.branch("feature", &head, false).unwrap();
        }
        t.repo.set_head("refs/heads/feature").unwrap();
        commit_file(&t.repo, "b.txt", "two");
        commit_file(&t.repo, "c.txt", "three");
        t.repo.set_head(&format!("refs/heads/{main}")).unwrap();
        commit_file(&t.repo, "d.txt", "main-ahead");

        let preview = merge_preview(&t.repo, "feature").unwrap();
        assert_eq!(preview.commits_from_branch, 2);
        assert_eq!(preview.commits_on_head, 1);
        let merged_in = merge_preview(&t.repo, &main).unwrap();
        assert_eq!(merged_in.commits_from_branch, 0);
    }

    #[test]
    fn stages_deleted_file() {
        let t = init();
        commit_file(&t.repo, "a.txt", "hello");
        std::fs::remove_file(t.path.join("a.txt")).unwrap();
        stage_path(&t.repo, "a.txt").unwrap();
        let index = t.repo.index().unwrap();
        assert!(index.get_path(Path::new("a.txt"), 0).is_none());
    }

    #[test]
    fn deletes_merged_branch_without_force() {
        let t = init();
        commit_file(&t.repo, "a.txt", "one");
        let head = t.repo.head().unwrap().peel_to_commit().unwrap();
        t.repo.branch("merged", &head, false).unwrap();
        let path = t.path.to_string_lossy().to_string();
        assert!(delete_branch("merged".into(), false, path).is_ok());
    }

    #[test]
    fn refuses_to_delete_unmerged_branch_without_force() {
        let t = init();
        commit_file(&t.repo, "a.txt", "one");
        let main = default_branch(&t.repo);
        let head = t.repo.head().unwrap().peel_to_commit().unwrap();
        t.repo.branch("feature", &head, false).unwrap();
        t.repo.set_head("refs/heads/feature").unwrap();
        commit_file(&t.repo, "b.txt", "two");
        t.repo.set_head(&format!("refs/heads/{main}")).unwrap();
        let path = t.path.to_string_lossy().to_string();
        assert!(delete_branch("feature".into(), false, path.clone()).is_err());
        assert!(delete_branch("feature".into(), true, path).is_ok());
    }

    #[test]
    fn filters_remote_head_and_marks_merged_branches() {
        let t = init();
        commit_file(&t.repo, "a.txt", "one");
        let head = t.repo.head().unwrap().peel_to_commit().unwrap();
        let main = default_branch(&t.repo);
        t.repo.branch("merged", &head, false).unwrap();
        t.repo
            .reference(
                &format!("refs/remotes/origin/{main}"),
                head.id(),
                true,
                "test",
            )
            .unwrap();
        t.repo
            .reference_symbolic(
                "refs/remotes/origin/HEAD",
                &format!("refs/remotes/origin/{main}"),
                true,
                "test",
            )
            .unwrap();

        let branches = branch_entries(&t.repo).unwrap();
        assert!(branches.iter().all(|b| b.name != "origin/HEAD"));
        assert!(branches.iter().find(|b| b.name == "merged").unwrap().merged);
    }

    #[test]
    fn paginates_log() {
        let t = init();
        commit_file(&t.repo, "a.txt", "0");
        for i in 1..5 {
            commit_file(&t.repo, "a.txt", &i.to_string());
        }
        let all = log_entries(&t.repo, 10, 0).unwrap();
        let page = log_entries(&t.repo, 2, 1).unwrap();
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].oid, all[1].oid);
        assert_eq!(page[1].oid, all[2].oid);
    }

    #[test]
    fn resolves_branch_names_and_compares_branches() {
        let t = init();
        commit_file(&t.repo, "a.txt", "0");
        let main = default_branch(&t.repo);
        let head = t.repo.head().unwrap().peel_to_commit().unwrap();
        t.repo.branch("feature", &head, false).unwrap();
        t.repo.set_head("refs/heads/feature").unwrap();
        commit_file(&t.repo, "b.txt", "1");
        t.repo.set_head(&format!("refs/heads/{main}")).unwrap();
        let feature_tip = t
            .repo
            .find_reference("refs/heads/feature")
            .unwrap()
            .target()
            .unwrap()
            .to_string();
        let path = t.path.to_string_lossy().to_string();

        let log = log_entries_for(&t.repo, 10, 0, Some("feature")).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].oid, feature_tip);

        let comparison =
            compare_branches(main.clone(), "feature".into(), Some(10), path.clone()).unwrap();
        assert_eq!(comparison.ahead, 1);
        assert_eq!(comparison.behind, 0);
        assert_eq!(comparison.head_oid, feature_tip);
        assert_eq!(comparison.commits.len(), 1);
        assert_eq!(comparison.commits[0].oid, feature_tip);

        let diff = get_commit_diff("feature".into(), path.clone()).unwrap();
        assert!(diff.contains("b.txt"));
        assert!(get_commit_diff("does-not-exist".into(), path).is_err());
    }

    #[test]
    fn discards_worktree_changes_without_peel_error() {
        let t = init();
        commit_file(&t.repo, "a.txt", "hello");
        std::fs::write(t.path.join("a.txt"), "changed").unwrap();
        let path = t.path.to_string_lossy().to_string();
        discard_file("a.txt".into(), path).unwrap();
        assert_eq!(
            std::fs::read_to_string(t.path.join("a.txt")).unwrap(),
            "hello"
        );
    }

    #[test]
    fn unstages_file_without_peel_error() {
        let t = init();
        commit_file(&t.repo, "a.txt", "hello");
        std::fs::write(t.path.join("a.txt"), "changed").unwrap();
        stage_path(&t.repo, "a.txt").unwrap();
        let path = t.path.to_string_lossy().to_string();
        unstage_file("a.txt".into(), path).unwrap();
        let status = t.repo.status_file(Path::new("a.txt")).unwrap();
        assert!(!status.contains(Status::INDEX_MODIFIED));
        assert!(status.contains(Status::WT_MODIFIED));
    }

    #[test]
    fn snapshot_gathers_repository_state() {
        let t = init();
        commit_file(&t.repo, "a.txt", "one");
        commit_file(&t.repo, "b.txt", "two");
        std::fs::write(t.path.join("c.txt"), "new").unwrap();
        let main = default_branch(&t.repo);
        let snap = get_snapshot(t.path.to_string_lossy().to_string(), Some(10), false).unwrap();
        assert_eq!(snap.repo.branch, main);
        assert!(snap.repo.dirty);
        assert_eq!(snap.status.len(), 1);
        assert_eq!(snap.log.len(), 2);
        assert!(snap.branches.iter().any(|b| b.is_head));
        assert_eq!(snap.user.name, "Test");
        assert!(snap.graph.nodes.iter().any(|n| n.is_head));
    }

    #[test]
    fn reads_and_resolves_conflicts_and_commits_merge() {
        let t = setup_conflict();
        let path = t.path.to_string_lossy().to_string();

        let repo = Repository::open(&t.path).unwrap();
        assert!(matches!(repo.state(), git2::RepositoryState::Merge));
        let info = get_repository_info(path.clone()).unwrap();
        assert!(info.merging);

        let conflict = get_conflict("a.txt".into(), path.clone()).unwrap();
        assert_eq!(conflict.path, "a.txt");
        assert!(!conflict.binary);
        assert!(conflict.content.contains("<<<<<<<"));
        assert_eq!(conflict.ours.as_deref(), Some("ours\n"));
        assert_eq!(conflict.theirs.as_deref(), Some("theirs\n"));
        assert_eq!(conflict.base.as_deref(), Some("base\n"));
        assert!(conflict.has_ours && conflict.has_theirs && conflict.has_base);

        resolve_conflict(
            "a.txt".into(),
            None,
            Some("resolved\n".into()),
            path.clone(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(t.path.join("a.txt")).unwrap(),
            "resolved\n"
        );

        let repo = Repository::open(&t.path).unwrap();
        assert!(repo.index().unwrap().conflicts().unwrap().next().is_none());

        let oid = commit("Merge feature".into(), None, None, path).unwrap();
        let repo = Repository::open(&t.path).unwrap();
        let merged = repo
            .find_commit(git2::Oid::from_str(&oid).unwrap())
            .unwrap();
        assert_eq!(merged.parent_count(), 2);
        assert!(!repo.path().join("MERGE_HEAD").exists());
        assert!(!repo.path().join("MERGE_MSG").exists());
        assert!(matches!(repo.state(), git2::RepositoryState::Clean));
    }

    #[test]
    fn resolves_conflict_by_taking_a_side_and_can_abort() {
        let t = setup_conflict();
        let path = t.path.to_string_lossy().to_string();

        resolve_conflict("a.txt".into(), Some("theirs".into()), None, path.clone()).unwrap();
        assert_eq!(
            std::fs::read_to_string(t.path.join("a.txt")).unwrap(),
            "theirs\n"
        );
        abort_merge(path).unwrap();
        let repo = Repository::open(&t.path).unwrap();
        assert!(matches!(repo.state(), git2::RepositoryState::Clean));
        assert_eq!(
            std::fs::read_to_string(t.path.join("a.txt")).unwrap(),
            "ours\n"
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn terminal_command_argv_uses_the_emulator_exec_flag() {
        let xfce = terminal_command_argv(&["xfce4-terminal".to_string()], "code .");
        assert_eq!(&xfce[..3], ["xfce4-terminal", "-x", "sh"]);
        assert_eq!(xfce[xfce.len() - 2], "-c");
        let script = xfce.last().unwrap();
        assert!(script.starts_with("code .\n"));
        assert!(script.contains("exec \"${SHELL:-sh}\""));

        let kitty = terminal_command_argv(&["kitty".to_string()], "code .");
        assert_eq!(&kitty[..3], ["kitty", "sh", "-c"]);

        let wezterm = terminal_command_argv(&["wezterm".to_string()], "code .");
        assert_eq!(&wezterm[..4], ["wezterm", "start", "--", "sh"]);

        let configured_wezterm =
            terminal_command_argv(&["wezterm".to_string(), "start".to_string()], "code .");
        assert_eq!(&configured_wezterm[..3], ["wezterm", "start", "--"]);

        let fallback = terminal_command_argv(&["some-terminal".to_string()], "code .");
        assert_eq!(&fallback[..2], ["some-terminal", "-e"]);
    }
}
