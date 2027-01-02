//! Local sessions across every harness.
//!
//! The seven operations, in terms of this module:
//!
//! | op        | call |
//! |-----------|------|
//! | list      | [`discover`] |
//! | read      | [`Session::read`] |
//! | write     | [`write()`] |
//! | open      | [`resume_command`] (caller execs it) |
//! | translate | [`Session::read`] + [`write()`] |
//! | continue  | [`Session::read`] + [`write()`] + [`resume_command`] |
//! | delete    | [`Session::delete`] |
//!
//! Everything here uses each harness's default on-disk location. For custom
//! roots, use the per-harness [`Store`]s directly.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use chrono::{DateTime, Utc};

use crate::common::{ArtifactSource, Block, Meta};
use crate::harness::{
    amp, antigravity, campfire, claude_code, codex, cowork, cursor, fx, grok, grok_bot, pi,
};

#[cfg(feature = "chatgpt")]
use crate::harness::chatgpt;
#[cfg(feature = "claude_chat")]
use crate::harness::claude_chat;
#[cfg(feature = "cowork_remote")]
use crate::harness::cowork_remote;

#[cfg(feature = "hermes")]
use crate::harness::hermes;

#[cfg(feature = "opencode")]
use crate::harness::cursor_desktop;
use crate::{Codec, Common, Error, Harness, HarnessId, Result, Store, Transcript};

#[cfg(feature = "opencode")]
use crate::harness::opencode;

/// One session found on this machine.
pub struct Session {
    pub harness: HarnessId,
    pub meta: Meta,
    /// When the session's backing store last changed — the file mtime for
    /// file-backed sessions. Unlike [`Meta::timestamp`] (when the session
    /// *started*), this moves as the session grows. `None` when the backend
    /// doesn't expose it.
    pub updated_at: Option<DateTime<Utc>>,
    locator: Locator,
}

enum Locator {
    #[cfg(feature = "cowork_remote")]
    CoworkRemote(cowork_remote::CoworkRemoteRef),
    Path(PathBuf),
    #[cfg(feature = "claude_chat")]
    ClaudeChatRemote(claude_chat::ClaudeChatRef),
    #[cfg(feature = "chatgpt")]
    ChatGptRemote(chatgpt::ChatGptRef),
    #[cfg(any(feature = "opencode", feature = "hermes"))]
    Id(String),
}

/// Every local session, newest first. Unreadable stores and sessions are
/// skipped. Sessions that started at the same instant (such as copies of one
/// id) are ordered by [`Session::updated_at`], newest first.
#[must_use]
pub fn discover() -> Vec<Session> {
    discover_with(|_, _| {})
}

/// [`discover`], reporting progress: `on_store(harness, sessions_so_far)` is
/// called before each store is scanned.
///
/// One dispatch arm per harness; length grows with the harness count.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn discover_with(mut on_store: impl FnMut(HarnessId, usize)) -> Vec<Session> {
    fn scan<S>(harness: HarnessId, store: Option<S>, out: &mut Vec<Session>)
    where
        S: Store<Ref = PathBuf>,
    {
        // No store (no home directory) or an unreadable one lists nothing.
        let discovered = store.map_or_else(Vec::new, |s| s.discover().unwrap_or_default());
        out.extend(discovered.into_iter().map(|d| Session {
            harness,
            meta: d.meta,
            updated_at: file_mtime(&d.reference),
            locator: Locator::Path(d.reference),
        }));
    }

    let mut out: Vec<Session> = Vec::new();
    on_store(HarnessId::ClaudeCode, out.len());
    scan(
        HarnessId::ClaudeCode,
        claude_code::ClaudeStore::default_root(),
        &mut out,
    );
    // Live web harnesses are deliberately excluded from aggregate discovery.
    on_store(HarnessId::Codex, out.len());
    scan(
        HarnessId::Codex,
        codex::CodexStore::default_root(),
        &mut out,
    );
    on_store(HarnessId::Pi, out.len());
    scan(HarnessId::Pi, pi::PiStore::default_root(), &mut out);
    on_store(HarnessId::Campfire, out.len());
    scan(
        HarnessId::Campfire,
        campfire::CampfireStore::default_root(),
        &mut out,
    );
    on_store(HarnessId::Cursor, out.len());
    scan(
        HarnessId::Cursor,
        cursor::CursorStore::default_root(),
        &mut out,
    );
    on_store(HarnessId::Grok, out.len());
    scan(HarnessId::Grok, grok::GrokStore::default_root(), &mut out);
    on_store(HarnessId::GrokBot, out.len());
    scan(
        HarnessId::GrokBot,
        grok_bot::GrokBotStore::default_root(),
        &mut out,
    );
    on_store(HarnessId::Fx, out.len());
    scan(HarnessId::Fx, fx::FxStore::default_root(), &mut out);
    on_store(HarnessId::Amp, out.len());
    scan(HarnessId::Amp, amp::AmpStore::default_root(), &mut out);
    on_store(HarnessId::Antigravity, out.len());
    scan_antigravity_roots(&antigravity::AntigravityStore::default_roots(), &mut out);
    on_store(HarnessId::Cowork, out.len());
    scan(
        HarnessId::Cowork,
        cowork::CoworkStore::default_root(),
        &mut out,
    );

    #[cfg(feature = "hermes")]
    {
        on_store(HarnessId::Hermes, out.len());
        if let Some(store) = hermes::HermesStore::default_root() {
            for d in store.discover().unwrap_or_default() {
                out.push(Session {
                    harness: HarnessId::Hermes,
                    meta: d.meta,
                    // The database doesn't surface a per-session mtime.
                    updated_at: None,
                    locator: Locator::Id(d.reference),
                });
            }
        }
    }

    #[cfg(feature = "opencode")]
    {
        on_store(HarnessId::CursorDesktop, out.len());
        if let Some(store) = cursor_desktop::CursorDesktopStore::default_root() {
            for d in store.discover().unwrap_or_default() {
                out.push(Session {
                    harness: HarnessId::CursorDesktop,
                    meta: d.meta,
                    // The database doesn't surface a per-session mtime.
                    updated_at: None,
                    locator: Locator::Id(d.reference),
                });
            }
        }
        on_store(HarnessId::OpenCode, out.len());
        if let Some(store) = opencode::OpenCodeStore::default_db() {
            for d in store.discover().unwrap_or_default() {
                out.push(Session {
                    harness: HarnessId::OpenCode,
                    meta: d.meta,
                    // The database doesn't surface a per-session mtime.
                    updated_at: None,
                    locator: Locator::Id(d.reference),
                });
            }
        }
    }

    sort_newest_first(&mut out);
    out
}

fn upsert_antigravity(
    by_id: &mut HashMap<String, (usize, Session)>,
    order: usize,
    session: Session,
) {
    let id = session.meta.id.clone();
    match by_id.get(&id) {
        Some((prev_order, prev))
            if (prev.updated_at, prev.meta.timestamp)
                > (session.updated_at, session.meta.timestamp)
                || ((prev.updated_at, prev.meta.timestamp)
                    == (session.updated_at, session.meta.timestamp)
                    && *prev_order <= order) => {}
        _ => {
            by_id.insert(id, (order, session));
        }
    }
}

fn scan_antigravity_roots(roots: &[antigravity::AntigravityStore], out: &mut Vec<Session>) {
    let mut by_id: HashMap<String, (usize, Session)> = HashMap::new();
    for (order, store) in roots.iter().enumerate() {
        for d in store.discover().unwrap_or_default() {
            let session = Session {
                harness: HarnessId::Antigravity,
                meta: d.meta,
                updated_at: file_mtime(&d.reference),
                locator: Locator::Path(d.reference),
            };
            upsert_antigravity(&mut by_id, order, session);
        }
    }
    out.extend(by_id.into_values().map(|(_, s)| s));
}

/// Discover at most `limit` Antigravity sessions matching `since`, `until`,
/// and `cwd_matches`, walking `*.db` files newest-mtime first across CLI and
/// Desktop roots so large stores avoid parsing older sessions once the top
/// `limit` is provably settled.
#[must_use]
pub fn discover_antigravity_limited(
    limit: usize,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    cwd_matches: impl Fn(Option<&str>) -> bool + Sync,
) -> Vec<Session> {
    discover_antigravity_from_roots_limited(
        &antigravity::AntigravityStore::default_roots(),
        limit,
        since,
        until,
        cwd_matches,
    )
}

#[cfg(feature = "opencode")]
fn discover_antigravity_from_roots_limited(
    roots: &[antigravity::AntigravityStore],
    limit: usize,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    cwd_matches: impl Fn(Option<&str>) -> bool + Sync,
) -> Vec<Session> {
    if limit == 0 {
        return Vec::new();
    }
    let mut candidates: Vec<(Option<DateTime<Utc>>, usize, PathBuf)> = Vec::new();
    for (order, store) in roots.iter().enumerate() {
        for (path, mtime) in store.list_db_paths() {
            candidates.push((mtime, order, path));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let grace = chrono::Duration::hours(1);
    let chunk_size = limit.clamp(16, 64);
    let mut by_id: HashMap<String, (usize, Session)> = HashMap::new();
    let mut top_keys: Vec<(DateTime<Utc>, Option<DateTime<Utc>>, usize)> = Vec::new();

    for chunk in candidates.chunks(chunk_size) {
        let head_mtime = chunk[0].0;
        if let (Some(since_ts), Some(mt)) = (since, head_mtime)
            && mt + grace < since_ts
        {
            break;
        }
        if top_keys.len() >= limit
            && let Some(mt) = head_mtime
            && mt + grace < top_keys[limit - 1].0
        {
            break;
        }

        let parsed = crate::harness::filter_map_parallel(chunk, |(mtime, order, path)| {
            let meta = roots[*order].load_meta(path).ok()?;
            Some((
                *order,
                Session {
                    harness: HarnessId::Antigravity,
                    meta,
                    updated_at: *mtime,
                    locator: Locator::Path(path.clone()),
                },
            ))
        });

        for (order, session) in parsed {
            upsert_antigravity(&mut by_id, order, session);
        }

        top_keys.clear();
        for (order, session) in by_id.values() {
            let matches_time = since.is_none_or(|t| session.meta.timestamp >= t)
                && until.is_none_or(|t| session.meta.timestamp <= t);
            let matches_cwd = cwd_matches(session.meta.cwd.as_deref());
            if matches_time && matches_cwd {
                top_keys.push((session.meta.timestamp, session.updated_at, *order));
            }
        }
        top_keys.sort_by_key(|&(ts, updated, order)| {
            (std::cmp::Reverse(ts), std::cmp::Reverse(updated), order)
        });
        top_keys.truncate(limit);
    }

    let mut out: Vec<Session> = by_id
        .into_values()
        .map(|(_, s)| s)
        .filter(|session| {
            let matches_time = since.is_none_or(|t| session.meta.timestamp >= t)
                && until.is_none_or(|t| session.meta.timestamp <= t);
            let matches_cwd = cwd_matches(session.meta.cwd.as_deref());
            matches_time && matches_cwd
        })
        .collect();
    sort_newest_first(&mut out);
    out.truncate(limit);
    out
}

#[cfg(not(feature = "opencode"))]
fn discover_antigravity_from_roots_limited(
    _roots: &[antigravity::AntigravityStore],
    _limit: usize,
    _since: Option<DateTime<Utc>>,
    _until: Option<DateTime<Utc>>,
    _cwd_matches: impl Fn(Option<&str>) -> bool + Sync,
) -> Vec<Session> {
    Vec::new()
}

/// Newest start time first. Copies of one session (Claude Code writes a
/// second store when a session is resumed from another cwd) share a start
/// time, so ties go to the most recently modified file: the first copy of an
/// id is the newest. A missing `updated_at` sorts after a known one; remaining
/// ties keep discovery order (the sort is stable).
fn sort_newest_first(sessions: &mut [Session]) {
    sessions.sort_by_key(|s| {
        (
            std::cmp::Reverse(s.meta.timestamp),
            std::cmp::Reverse(s.updated_at),
        )
    });
}

/// Discover one harness, surfacing remote errors when a live source is
/// explicitly requested. Other harnesses retain the tolerant aggregate scan.
///
/// # Errors
/// When the explicitly selected live backend rejects access or changes shape.
#[allow(clippy::too_many_lines)]
pub fn discover_harness(harness: HarnessId) -> Result<Vec<Session>> {
    fn scan<S>(harness: HarnessId, store: Option<S>, out: &mut Vec<Session>)
    where
        S: Store<Ref = PathBuf>,
    {
        let discovered = store.map_or_else(Vec::new, |s| s.discover().unwrap_or_default());
        out.extend(discovered.into_iter().map(|d| Session {
            harness,
            meta: d.meta,
            updated_at: file_mtime(&d.reference),
            locator: Locator::Path(d.reference),
        }));
    }

    #[cfg(feature = "cowork_remote")]
    if harness == HarnessId::CoworkRemote {
        let mut out = Vec::new();
        discover_cowork_remote_into(&mut out)?;
        out.sort_by_key(|session| std::cmp::Reverse(session.meta.timestamp));
        return Ok(out);
    }
    #[cfg(not(feature = "cowork_remote"))]
    if harness == HarnessId::CoworkRemote {
        return Err(Error::Remote {
            harness: "cowork_remote",
            detail:
                "live cloud Cowork support was not compiled in (enable the `cowork_remote` feature)"
                    .to_string(),
        });
    }
    #[cfg(feature = "claude_chat")]
    if harness == HarnessId::ClaudeChat {
        let mut out = Vec::new();
        discover_claude_chat_into(&mut out)?;
        out.sort_by_key(|session| std::cmp::Reverse(session.meta.timestamp));
        return Ok(out);
    }
    #[cfg(not(feature = "claude_chat"))]
    if harness == HarnessId::ClaudeChat {
        return Err(Error::Remote {
            harness: "claude_chat",
            detail:
                "live Claude Chat support was not compiled in (enable the `claude_chat` feature)"
                    .to_string(),
        });
    }
    #[cfg(feature = "chatgpt")]
    if harness == HarnessId::ChatGpt {
        let mut out = Vec::new();
        discover_chatgpt_into(&mut out)?;
        out.sort_by_key(|session| std::cmp::Reverse(session.meta.timestamp));
        return Ok(out);
    }
    #[cfg(not(feature = "chatgpt"))]
    if harness == HarnessId::ChatGpt {
        return Err(Error::Remote {
            harness: "chatgpt",
            detail: "live ChatGPT support was not compiled in (enable the `chatgpt` feature)"
                .to_string(),
        });
    }
    let mut out = Vec::new();
    match harness {
        HarnessId::ClaudeCode => scan(harness, claude_code::ClaudeStore::default_root(), &mut out),
        HarnessId::Codex => scan(harness, codex::CodexStore::default_root(), &mut out),
        HarnessId::Pi => scan(harness, pi::PiStore::default_root(), &mut out),
        HarnessId::Campfire => scan(harness, campfire::CampfireStore::default_root(), &mut out),
        HarnessId::Cursor => scan(harness, cursor::CursorStore::default_root(), &mut out),
        HarnessId::Grok => scan(harness, grok::GrokStore::default_root(), &mut out),
        HarnessId::GrokBot => scan(harness, grok_bot::GrokBotStore::default_root(), &mut out),
        HarnessId::Fx => scan(harness, fx::FxStore::default_root(), &mut out),
        HarnessId::Amp => scan(harness, amp::AmpStore::default_root(), &mut out),
        HarnessId::Antigravity => {
            scan_antigravity_roots(&antigravity::AntigravityStore::default_roots(), &mut out);
        }
        HarnessId::Cowork => scan(harness, cowork::CoworkStore::default_root(), &mut out),
        #[cfg(feature = "hermes")]
        HarnessId::Hermes => {
            if let Some(store) = hermes::HermesStore::default_root() {
                for d in store.discover().unwrap_or_default() {
                    out.push(Session {
                        harness,
                        meta: d.meta,
                        updated_at: None,
                        locator: Locator::Id(d.reference),
                    });
                }
            }
        }
        #[cfg(feature = "opencode")]
        HarnessId::CursorDesktop => {
            if let Some(store) = cursor_desktop::CursorDesktopStore::default_root() {
                for d in store.discover().unwrap_or_default() {
                    out.push(Session {
                        harness,
                        meta: d.meta,
                        updated_at: None,
                        locator: Locator::Id(d.reference),
                    });
                }
            }
        }
        #[cfg(feature = "opencode")]
        HarnessId::OpenCode => {
            if let Some(store) = opencode::OpenCodeStore::default_db() {
                for d in store.discover().unwrap_or_default() {
                    out.push(Session {
                        harness,
                        meta: d.meta,
                        updated_at: None,
                        locator: Locator::Id(d.reference),
                    });
                }
            }
        }
        _ => {}
    }
    sort_newest_first(&mut out);
    Ok(out)
}

/// The sessions a `--from` selection names: every local harness when
/// `from` is `None`, else that one harness. This is the only path that
/// reaches a live web source, and only when it is named explicitly — an omitted
/// `from` never contacts a live source.
///
/// # Errors
/// When the explicitly selected live backend rejects access or changes shape.
pub fn discover_scoped(from: Option<HarnessId>) -> Result<Vec<Session>> {
    match from {
        None => Ok(discover()),
        Some(harness) => discover_harness(harness),
    }
}

#[cfg(feature = "cowork_remote")]
fn discover_cowork_remote_into(out: &mut Vec<Session>) -> Result<()> {
    let store = cowork_remote::CoworkRemoteStore::from_desktop()?;
    for discovered in Store::discover(&store)? {
        out.push(Session {
            harness: HarnessId::CoworkRemote,
            meta: discovered.meta,
            updated_at: discovered.reference.updated_at,
            locator: Locator::CoworkRemote(discovered.reference),
        });
    }
    Ok(())
}

#[cfg(feature = "claude_chat")]
fn discover_claude_chat_into(out: &mut Vec<Session>) -> Result<()> {
    let store = claude_chat::ClaudeChatStore::from_desktop()?;
    for discovered in Store::discover(&store)? {
        out.push(Session {
            harness: HarnessId::ClaudeChat,
            meta: discovered.meta,
            updated_at: discovered.reference.updated_at,
            locator: Locator::ClaudeChatRemote(discovered.reference),
        });
    }
    Ok(())
}

#[cfg(feature = "chatgpt")]
fn discover_chatgpt_into(out: &mut Vec<Session>) -> Result<()> {
    let store = chatgpt::ChatGptStore::from_codex()?;
    for discovered in Store::discover(&store)? {
        out.push(Session {
            harness: HarnessId::ChatGpt,
            meta: discovered.meta,
            updated_at: discovered.reference.updated_at,
            locator: Locator::ChatGptRemote(discovered.reference),
        });
    }
    Ok(())
}

fn file_mtime(path: &Path) -> Option<DateTime<Utc>> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<Utc>::from(modified))
}

impl Session {
    /// Where the session lives, for display: a path, or a database id.
    #[must_use]
    pub fn location(&self) -> String {
        match &self.locator {
            Locator::Path(p) => p.display().to_string(),
            #[cfg(feature = "cowork_remote")]
            Locator::CoworkRemote(reference) => {
                format!("https://claude.ai/cowork/{}", reference.session_id)
            }
            #[cfg(feature = "claude_chat")]
            Locator::ClaudeChatRemote(reference) => {
                format!("https://claude.ai/chat/{}", reference.conversation_uuid)
            }
            #[cfg(feature = "chatgpt")]
            Locator::ChatGptRemote(reference) => {
                format!("https://chatgpt.com/c/{}", reference.conversation_id)
            }
            #[cfg(any(feature = "opencode", feature = "hermes"))]
            Locator::Id(id) => format!("{} db session {id}", self.harness),
        }
    }

    /// Load and convert to the canonical model.
    ///
    /// # Errors
    /// When the session no longer exists, doesn't parse, or its store's
    /// backend is unavailable.
    pub fn read(&self) -> Result<Transcript<Common>> {
        fn go<S>(store: Option<S>, path: &PathBuf) -> Result<Transcript<Common>>
        where
            S: Store<Ref = PathBuf>,
            S::H: Codec,
        {
            <S::H as Codec>::to_common(&required(store)?.load(path)?)
        }
        match (&self.harness, &self.locator) {
            (HarnessId::ClaudeCode, Locator::Path(p)) => {
                go(claude_code::ClaudeStore::default_root(), p)
            }
            #[cfg(feature = "cowork_remote")]
            (HarnessId::CoworkRemote, Locator::CoworkRemote(reference)) => {
                let store = cowork_remote::CoworkRemoteStore::from_desktop()?;
                cowork_remote::CoworkRemote::to_common(&store.load(reference)?)
            }
            #[cfg(feature = "claude_chat")]
            (HarnessId::ClaudeChat, Locator::ClaudeChatRemote(reference)) => {
                let store = claude_chat::ClaudeChatStore::from_desktop()?;
                claude_chat::ClaudeChat::to_common(&store.load(reference)?)
            }
            #[cfg(feature = "chatgpt")]
            (HarnessId::ChatGpt, Locator::ChatGptRemote(reference)) => {
                let store = chatgpt::ChatGptStore::from_codex()?;
                chatgpt::ChatGpt::to_common(&store.load(reference)?)
            }
            (HarnessId::Codex, Locator::Path(p)) => go(codex::CodexStore::default_root(), p),
            (HarnessId::Pi, Locator::Path(p)) => go(pi::PiStore::default_root(), p),
            (HarnessId::Campfire, Locator::Path(p)) => {
                go(campfire::CampfireStore::default_root(), p)
            }
            (HarnessId::Cursor, Locator::Path(p)) => go(cursor::CursorStore::default_root(), p),
            (HarnessId::Grok, Locator::Path(p)) => go(grok::GrokStore::default_root(), p),
            (HarnessId::GrokBot, Locator::Path(p)) => go(grok_bot::GrokBotStore::default_root(), p),
            (HarnessId::Fx, Locator::Path(p)) => go(fx::FxStore::default_root(), p),
            (HarnessId::Amp, Locator::Path(p)) => go(amp::AmpStore::default_root(), p),
            (HarnessId::Antigravity, Locator::Path(p)) => {
                #[cfg(feature = "opencode")]
                let store = antigravity::AntigravityStore::default_store_for(p)
                    .or_else(antigravity::AntigravityStore::default_root);
                #[cfg(not(feature = "opencode"))]
                let store = antigravity::AntigravityStore::default_root();
                go(store, p)
            }
            (HarnessId::Cowork, Locator::Path(p)) => go(cowork::CoworkStore::default_root(), p),
            #[cfg(feature = "hermes")]
            (HarnessId::Hermes, Locator::Id(id)) => {
                hermes::Hermes::to_common(&required(hermes::HermesStore::default_root())?.load(id)?)
            }
            #[cfg(feature = "opencode")]
            (HarnessId::CursorDesktop, Locator::Id(id)) => {
                let store = required(cursor_desktop::CursorDesktopStore::default_root())?;
                cursor_desktop::CursorDesktop::to_common(&store.load(id)?)
            }
            #[cfg(feature = "opencode")]
            (HarnessId::OpenCode, Locator::Id(id)) => opencode::OpenCode::to_common(
                &required(opencode::OpenCodeStore::default_db())?.load(id)?,
            ),
            _ => Err(mismatch(self.harness)),
        }
    }

    /// Remove the session from its harness (see [`Store::delete`] for what
    /// removal means per backend).
    ///
    /// # Errors
    /// When the session no longer exists or the backend rejects the removal.
    pub fn delete(&self) -> Result<()> {
        fn go<S>(store: Option<S>, path: &PathBuf) -> Result<()>
        where
            S: Store<Ref = PathBuf>,
        {
            required(store)?.delete(path)
        }
        match (&self.harness, &self.locator) {
            (HarnessId::ClaudeCode, Locator::Path(p)) => {
                go(claude_code::ClaudeStore::default_root(), p)
            }
            #[cfg(feature = "cowork_remote")]
            (HarnessId::CoworkRemote, Locator::CoworkRemote(_)) => {
                Err(cowork_remote::read_only_error())
            }
            #[cfg(feature = "claude_chat")]
            (HarnessId::ClaudeChat, Locator::ClaudeChatRemote(reference)) => {
                claude_chat::ClaudeChatStore::from_desktop()?.delete(reference)
            }
            #[cfg(feature = "chatgpt")]
            (HarnessId::ChatGpt, Locator::ChatGptRemote(reference)) => {
                chatgpt::ChatGptStore::from_codex()?.delete(reference)
            }
            (HarnessId::Codex, Locator::Path(p)) => go(codex::CodexStore::default_root(), p),
            (HarnessId::Pi, Locator::Path(p)) => go(pi::PiStore::default_root(), p),
            (HarnessId::Campfire, Locator::Path(p)) => {
                go(campfire::CampfireStore::default_root(), p)
            }
            (HarnessId::Cursor, Locator::Path(p)) => go(cursor::CursorStore::default_root(), p),
            (HarnessId::Grok, Locator::Path(p)) => go(grok::GrokStore::default_root(), p),
            (HarnessId::GrokBot, Locator::Path(p)) => go(grok_bot::GrokBotStore::default_root(), p),
            (HarnessId::Fx, Locator::Path(p)) => go(fx::FxStore::default_root(), p),
            (HarnessId::Amp, Locator::Path(p)) => go(amp::AmpStore::default_root(), p),
            (HarnessId::Antigravity, Locator::Path(p)) => {
                #[cfg(feature = "opencode")]
                let store = antigravity::AntigravityStore::default_store_for(p)
                    .or_else(antigravity::AntigravityStore::default_root);
                #[cfg(not(feature = "opencode"))]
                let store = antigravity::AntigravityStore::default_root();
                go(store, p)
            }
            (HarnessId::Cowork, Locator::Path(p)) => go(cowork::CoworkStore::default_root(), p),
            // Errors: the Hermes store is read-only.
            #[cfg(feature = "hermes")]
            (HarnessId::Hermes, Locator::Id(id)) => {
                required(hermes::HermesStore::default_root())?.delete(id)
            }
            #[cfg(feature = "opencode")]
            (HarnessId::CursorDesktop, Locator::Id(id)) => {
                required(cursor_desktop::CursorDesktopStore::default_root())?.delete(id)
            }
            #[cfg(feature = "opencode")]
            (HarnessId::OpenCode, Locator::Id(id)) => {
                required(opencode::OpenCodeStore::default_db())?.delete(id)
            }
            _ => Err(mismatch(self.harness)),
        }
    }

    /// The command that resumes this session in its own harness.
    #[must_use]
    pub fn resume_command(&self) -> (String, Vec<String>) {
        resume_command(self.harness, &self.meta.id)
    }
}

/// Per-session change cursors, positionally aligned with `sessions` — the
/// batched form of [`Store::fingerprints`] across every harness, for callers
/// that cache parsed transcripts and want to know which ones to re-read.
/// A cursor is an opaque string that changes whenever the session's backing
/// data does; an empty string means the backend could not establish one, and
/// a cache should treat the session as changed.
///
/// File-backed sessions fall back to the file's mtime and size when their
/// store reports nothing. Stores are queried once per harness.
#[must_use]
pub fn fingerprints(sessions: &[Session]) -> Vec<String> {
    let mut by_harness: HashMap<HarnessId, Vec<usize>> = HashMap::new();
    for (i, s) in sessions.iter().enumerate() {
        by_harness.entry(s.harness).or_default().push(i);
    }

    let mut out = vec![String::new(); sessions.len()];
    for (harness, at) in by_harness {
        let group = Group {
            at: &at,
            sessions,
            out: &mut out,
        };
        match harness {
            HarnessId::ClaudeCode => group.files(claude_code::ClaudeStore::default_root()),
            #[cfg(feature = "claude_chat")]
            HarnessId::ClaudeChat => {
                group.claude_chat_remote(claude_chat::ClaudeChatStore::from_desktop());
            }
            #[cfg(feature = "chatgpt")]
            HarnessId::ChatGpt => {
                group.chatgpt_remote(chatgpt::ChatGptStore::from_codex());
            }
            HarnessId::Codex => group.files(codex::CodexStore::default_root()),
            HarnessId::Pi => group.files(pi::PiStore::default_root()),
            HarnessId::Campfire => group.files(campfire::CampfireStore::default_root()),
            HarnessId::Cursor => group.files(cursor::CursorStore::default_root()),
            HarnessId::Grok => group.files(grok::GrokStore::default_root()),
            HarnessId::GrokBot => group.files(grok_bot::GrokBotStore::default_root()),
            HarnessId::Fx => group.files(fx::FxStore::default_root()),
            HarnessId::Amp => group.files(amp::AmpStore::default_root()),
            HarnessId::Antigravity => group.files(antigravity::AntigravityStore::default_root()),
            HarnessId::Cowork => group.files(cowork::CoworkStore::default_root()),
            #[cfg(feature = "hermes")]
            HarnessId::Hermes => group.ids(hermes::HermesStore::default_root()),
            #[cfg(feature = "opencode")]
            HarnessId::CursorDesktop => {
                group.ids(cursor_desktop::CursorDesktopStore::default_root());
            }
            #[cfg(feature = "opencode")]
            HarnessId::OpenCode => group.ids(opencode::OpenCodeStore::default_db()),
            // Not discovered (no store), or compiled out: no cursor.
            _ => {}
        }
    }
    out
}

/// One harness's slice of a [`fingerprints`] call: which sessions, and where
/// their cursors go.
struct Group<'a> {
    at: &'a [usize],
    sessions: &'a [Session],
    out: &'a mut [String],
}

impl Group<'_> {
    fn files<S>(self, store: Option<S>)
    where
        S: Store<Ref = PathBuf>,
    {
        let paths: Vec<PathBuf> = self
            .at
            .iter()
            .filter_map(|&i| self.sessions[i].path().cloned())
            .collect();
        let by_path = store
            .and_then(|s| s.fingerprints(&paths).ok())
            .unwrap_or_default();
        for &i in self.at {
            if let Some(p) = self.sessions[i].path() {
                let known = by_path
                    .get(&p.to_string_lossy().into_owned())
                    .cloned()
                    .unwrap_or_default();
                self.out[i] = if known.is_empty() {
                    claude_code::file_fingerprint(p)
                } else {
                    known
                };
            }
        }
    }

    #[cfg(feature = "claude_chat")]
    fn claude_chat_remote(self, store: Result<claude_chat::ClaudeChatStore>) {
        let refs: Vec<claude_chat::ClaudeChatRef> = self
            .at
            .iter()
            .filter_map(|&index| self.sessions[index].claude_chat_remote().cloned())
            .collect();
        let by_ref = store
            .ok()
            .and_then(|store| store.fingerprints(&refs).ok())
            .unwrap_or_default();
        for &index in self.at {
            if let Some(reference) = self.sessions[index].claude_chat_remote() {
                self.out[index] = by_ref.get(&reference.key()).cloned().unwrap_or_default();
            }
        }
    }

    #[cfg(feature = "chatgpt")]
    fn chatgpt_remote(self, store: Result<chatgpt::ChatGptStore>) {
        let refs: Vec<chatgpt::ChatGptRef> = self
            .at
            .iter()
            .filter_map(|&index| self.sessions[index].chatgpt_remote().cloned())
            .collect();
        let by_ref = store
            .ok()
            .and_then(|store| store.fingerprints(&refs).ok())
            .unwrap_or_default();
        for &index in self.at {
            if let Some(reference) = self.sessions[index].chatgpt_remote() {
                self.out[index] = by_ref.get(&reference.key()).cloned().unwrap_or_default();
            }
        }
    }

    #[cfg(any(feature = "opencode", feature = "hermes"))]
    fn ids<S>(self, store: Option<S>)
    where
        S: Store<Ref = String>,
    {
        let ids: Vec<String> = self
            .at
            .iter()
            .filter_map(|&i| self.sessions[i].id().cloned())
            .collect();
        let by_id = store
            .and_then(|s| s.fingerprints(&ids).ok())
            .unwrap_or_default();
        for &i in self.at {
            if let Some(id) = self.sessions[i].id() {
                self.out[i] = by_id.get(id).cloned().unwrap_or_default();
            }
        }
    }
}

impl Session {
    /// The file behind a file-backed session.
    // Option for symmetry with `id`: without the SQLite features every
    // session is file-backed and the None arm compiles out.
    #[allow(clippy::unnecessary_wraps)]
    fn path(&self) -> Option<&PathBuf> {
        match &self.locator {
            Locator::Path(p) => Some(p),
            #[cfg(feature = "cowork_remote")]
            Locator::CoworkRemote(_) => None,
            #[cfg(feature = "claude_chat")]
            Locator::ClaudeChatRemote(_) => None,
            #[cfg(feature = "chatgpt")]
            Locator::ChatGptRemote(_) => None,
            #[cfg(any(feature = "opencode", feature = "hermes"))]
            Locator::Id(_) => None,
        }
    }

    #[cfg(feature = "claude_chat")]
    fn claude_chat_remote(&self) -> Option<&claude_chat::ClaudeChatRef> {
        match &self.locator {
            Locator::ClaudeChatRemote(reference) => Some(reference),
            Locator::Path(_) => None,
            #[cfg(feature = "cowork_remote")]
            Locator::CoworkRemote(_) => None,
            #[cfg(feature = "chatgpt")]
            Locator::ChatGptRemote(_) => None,
            #[cfg(any(feature = "opencode", feature = "hermes"))]
            Locator::Id(_) => None,
        }
    }

    #[cfg(feature = "chatgpt")]
    fn chatgpt_remote(&self) -> Option<&chatgpt::ChatGptRef> {
        match &self.locator {
            Locator::ChatGptRemote(reference) => Some(reference),
            Locator::Path(_) => None,
            #[cfg(feature = "cowork_remote")]
            Locator::CoworkRemote(_) => None,
            #[cfg(feature = "claude_chat")]
            Locator::ClaudeChatRemote(_) => None,
            #[cfg(any(feature = "opencode", feature = "hermes"))]
            Locator::Id(_) => None,
        }
    }

    /// The database id behind an id-backed session.
    #[cfg(any(feature = "opencode", feature = "hermes"))]
    fn id(&self) -> Option<&String> {
        match &self.locator {
            Locator::Id(id) => Some(id),
            Locator::Path(_) => None,
            #[cfg(feature = "cowork_remote")]
            Locator::CoworkRemote(_) => None,
            #[cfg(feature = "claude_chat")]
            Locator::ClaudeChatRemote(_) => None,
            #[cfg(feature = "chatgpt")]
            Locator::ChatGptRemote(_) => None,
        }
    }
}

/// The outcome of [`write()`]: the id the target harness resumes by, and a
/// human-readable location.
pub struct Written {
    pub id: String,
    pub location: String,
}

/// Optional knobs for [`write_with`].
#[derive(Debug, Clone, Copy, Default)]
pub struct WriteOpts<'a> {
    /// Override the harness's default on-disk root (file-backed stores).
    pub root: Option<&'a Path>,
    /// Harness-specific mint / import metadata (JSON object). Unknown keys are
    /// ignored by harnesses that do not consume them yet.
    pub metadata: Option<&'a serde_json::Value>,
}

/// Persist a canonical transcript in `target`'s native, resumable format.
/// `root` overrides the harness's default on-disk root (file-backed stores
/// only; `OpenCode` always goes through `opencode import` into the live
/// database, so a root override for it is refused rather than silently
/// redirected).
///
/// # Errors
/// When conversion to the target fails or its store rejects the write.
pub fn write(
    target: HarnessId,
    common: &Transcript<Common>,
    root: Option<&Path>,
) -> Result<Written> {
    write_with(
        target,
        common,
        WriteOpts {
            root,
            metadata: None,
        },
    )
}

/// [`write`] with optional harness-specific [`WriteOpts::metadata`].
///
/// # Errors
/// When conversion to the target fails or its store rejects the write.
// One dispatch arm per harness; length grows with the harness count, not
// with complexity.
#[allow(clippy::too_many_lines)]
pub fn write_with(
    target: HarnessId,
    common: &Transcript<Common>,
    opts: WriteOpts<'_>,
) -> Result<Written> {
    fn go<S>(
        store: Option<S>,
        make: impl FnOnce(PathBuf) -> S,
        root: Option<&Path>,
        common: &Transcript<Common>,
        default_dir: impl FnOnce(S) -> PathBuf,
    ) -> Result<Written>
    where
        S: Store,
        S::H: Codec,
        S::Ref: std::fmt::Debug,
    {
        let dir = root.map_or_else(
            || required(store).map(default_dir),
            |dir| Ok(dir.to_path_buf()),
        )?;
        let prepared = materialize_artifacts(common, &dir.join("txcript-artifacts"))?;
        let store = make(dir);
        let native = <S::H as Codec>::from_common(&prepared)?;
        let saved = store.save(&native)?;
        Ok(Written {
            id: saved.id,
            location: format!("{:?}", saved.reference),
        })
    }

    let root = opts.root;
    match target {
        HarnessId::ClaudeCode => write_claude_code(common, root),
        // Live web sources are server-authoritative and have no import. Their
        // additional in-place-resume refusals live in the CLI because that
        // path deliberately bypasses `write` for existing sessions.
        HarnessId::CoworkRemote => Err(crate::harness::cowork_remote::read_only_error()),
        HarnessId::ClaudeChat => Err(Error::Unconvertible {
            harness: "claude_chat",
            detail: "Claude Chat is a live read-only source; sessions can be pulled out and converted into another harness, but never continued into Claude"
                .to_string(),
        }),
        HarnessId::ChatGpt => Err(Error::Unconvertible {
            harness: "chatgpt",
            detail: "ChatGPT is a live read-only source; sessions can be pulled out and converted into another harness, but never continued into ChatGPT"
                .to_string(),
        }),
        HarnessId::Codex => go(
            codex::CodexStore::default_root(),
            codex::CodexStore::new,
            root,
            common,
            |s| s.sessions_dir,
        ),
        HarnessId::Pi => go(
            pi::PiStore::default_root(),
            pi::PiStore::new,
            root,
            common,
            |s| s.sessions_dir,
        ),
        HarnessId::Campfire => go(
            campfire::CampfireStore::default_root(),
            campfire::CampfireStore::new,
            root,
            common,
            |s| s.sessions_dir,
        ),
        HarnessId::Cursor => go(
            cursor::CursorStore::default_root(),
            cursor::CursorStore::new,
            root,
            common,
            |s| s.chats_dir,
        ),
        HarnessId::Grok => go(
            grok::GrokStore::default_root(),
            grok::GrokStore::new,
            root,
            common,
            |s| s.sessions_dir,
        ),
        // Live continue-into mints a box-harness agent via the local gateway
        // and seeds `store.db` transcript_entries (plus agent-transcripts
        // JSONL). A root override writes JSONL only — useful for tests and
        // offline conversion, but the UI will not show that history.
        HarnessId::GrokBot => {
            if let Some(dir) = root {
                let store = grok_bot::GrokBotStore::new(dir);
                let prepared = materialize_artifacts(common, &dir.join("txcript-artifacts"))?;
                let native = grok_bot::GrokBot::from_common(&prepared)?;
                let saved = store.save(&native)?;
                Ok(Written {
                    id: saved.id,
                    location: saved.reference.display().to_string(),
                })
            } else {
                let store = required(grok_bot::GrokBotStore::default_root())?;
                let prepared = materialize_artifacts(common, &store.root.join("txcript-artifacts"))?;
                let saved = grok_bot::mint_with_history(&prepared, opts.metadata)?;
                Ok(Written {
                    id: saved.id,
                    location: saved.reference.display().to_string(),
                })
            }
        }
        HarnessId::Fx => go(
            fx::FxStore::default_root(),
            fx::FxStore::new,
            root,
            common,
            |s| s.sessions_dir,
        ),
        // Hermes's state.db is read-only in txcript and Hermes has no
        // session-import command. Sessions convert *from* Hermes, never
        // into it.
        HarnessId::Hermes => Err(Error::Unconvertible {
            harness: "hermes",
            detail: "Hermes state.db is read-only and Hermes has no session \
                     import command; sessions can be converted from Hermes, \
                     but not continued into it"
                .to_string(),
        }),
        // Amp is server-authoritative: threads live on ampcode.com and the
        // CLI has no import, so a locally written thread can never be
        // resumed. Sessions convert *from* amp, never into it.
        HarnessId::Amp => Err(Error::Unconvertible {
            harness: "amp",
            detail: "amp has no thread import (threads are server-side); \
                     sessions cannot be continued into amp — convert from amp \
                     instead"
                .to_string(),
        }),
        HarnessId::Antigravity => go(
            antigravity::AntigravityStore::default_root(),
            antigravity::AntigravityStore::new,
            root,
            common,
            |s| s.root,
        ),
        HarnessId::Cowork => {
            let store = match root { Some(dir) => cowork::CoworkStore::new(dir), None => required(cowork::CoworkStore::default_root())? };
            // Resolve the active account before writing any files.
            let account = store.active_account_dir()?;
            let native = cowork::Cowork::from_common(common)?;
            let mut common = common.clone();
            common.meta.id.clone_from(&native.meta.id);
            let prepared = materialize_artifacts(&common, &account.join(&native.meta.id).join("uploads"))?;
            let native = cowork::Cowork::from_common(&prepared)?;
            let saved = store.save(&native)?;
            Ok(Written { id: saved.id, location: saved.reference.display().to_string() })
        }
        // Simple is an interchange *input*: documents are handed to txcript
        // directly (a file, stdin, the WASM text API) rather than managed in
        // a directory of its own, so there is nowhere to write one back to.
        HarnessId::Simple => Err(Error::Unconvertible {
            harness: "simple",
            detail: "simple is an interchange input; sessions are continued \
                     from Simple documents, not written into them"
                .to_string(),
        }),
        // `opencode import` writes into the live database wherever it lives;
        // honoring a root override is impossible, and ignoring it would send
        // an "export" into the user's real store.
        HarnessId::OpenCode if root.is_some() => Err(Error::Unconvertible {
            harness: "opencode",
            detail: "opencode sessions can only be imported into the live \
                     opencode database (via `opencode import`); writing to \
                     an alternate directory is not supported"
                .to_string(),
        }),
        HarnessId::OpenCode => write_opencode(common),
        // The desktop app reads one fixed database; a root override names an
        // alternate `User` directory rather than a session directory.
        HarnessId::CursorDesktop => write_cursor_desktop(common, root),
    }
}

fn write_claude_code(common: &Transcript<Common>, root: Option<&Path>) -> Result<Written> {
    let store = match root {
        Some(dir) => claude_code::ClaudeStore::new(dir.to_path_buf()),
        None => required(claude_code::ClaudeStore::default_root())?,
    };
    let prepared = materialize_artifacts_for_claude_code(common, &store.root)?;
    let native = claude_code::ClaudeCode::from_common(&prepared)?;
    let saved = store.save(&native)?;
    Ok(Written {
        id: saved.id,
        location: saved.reference.display().to_string(),
    })
}

fn materialize_artifacts_for_claude_code(
    common: &Transcript<Common>,
    projects_root: &Path,
) -> Result<Transcript<Common>> {
    crate::harness::checked_id_component(claude_code::ClaudeCode::NAME, &common.meta.id)?;
    let artifact_root = projects_root
        .join(claude_code::encode_project_dir(
            common.meta.cwd.as_deref().unwrap_or_default(),
        ))
        .join(&common.meta.id)
        .join("artifacts");
    materialize_artifacts(common, &artifact_root)
}

fn materialize_artifacts(common: &Transcript<Common>, root: &Path) -> Result<Transcript<Common>> {
    use std::io::Write;
    const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
    crate::harness::checked_id_component("artifact", &common.meta.id)?;
    // A fresh directory prevents a repeated continuation from replacing files
    // used by an earlier session, including when two files share a name.
    let artifact_root = root.join(format!("{}-{}", common.meta.id, uuid::Uuid::new_v4()));
    let mut created = false;
    let mut prepared = common.clone();
    for (message_index, message) in prepared.body.iter_mut().enumerate() {
        for (block_index, block) in message.content.iter_mut().enumerate() {
            let Block::Artifact { artifact } = block else {
                continue;
            };
            let (bytes, media_type) = match &artifact.source {
                ArtifactSource::Path { path, media_type } => {
                    use std::io::Read;
                    let file = std::fs::File::open(path)?;
                    if !file.metadata()?.is_file() {
                        return Err(artifact_error("attachment is not a regular file"));
                    }
                    let mut bytes = Vec::new();
                    file.take((MAX_ARTIFACT_BYTES + 1) as u64)
                        .read_to_end(&mut bytes)?;
                    if bytes.len() > MAX_ARTIFACT_BYTES {
                        return Err(artifact_error("artifact exceeds the size limit"));
                    }
                    (bytes, media_type.clone())
                }
                ArtifactSource::Text { text, media_type } => {
                    if text.len() > MAX_ARTIFACT_BYTES {
                        return Err(artifact_error("artifact exceeds the size limit"));
                    }
                    (text.as_bytes().to_vec(), media_type.clone())
                }
                ArtifactSource::Base64 { data, media_type } => {
                    let max_encoded = MAX_ARTIFACT_BYTES
                        .saturating_mul(4)
                        .saturating_div(3)
                        .saturating_add(4);
                    if data.len() > max_encoded {
                        return Err(artifact_error("artifact exceeds the size limit"));
                    }
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(|_| artifact_error("artifact contains invalid base64"))?;
                    if bytes.len() > MAX_ARTIFACT_BYTES {
                        return Err(artifact_error("artifact exceeds the size limit"));
                    }
                    (bytes, media_type.clone())
                }
            };
            if !created {
                std::fs::create_dir_all(root)?;
                std::fs::create_dir(&artifact_root)?;
                created = true;
            }
            let directory = artifact_root.join(format!("{message_index}-{block_index}"));
            std::fs::create_dir(&directory)?;
            let path = directory.join(safe_artifact_name(&artifact.name));
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?
                .write_all(&bytes)?;
            let path = std::path::absolute(&path).unwrap_or(path);
            artifact.source = ArtifactSource::Path {
                path: path.to_string_lossy().into_owned(),
                media_type,
            };
        }
    }
    Ok(prepared)
}

fn safe_artifact_name(name: &str) -> String {
    let mut safe = String::new();
    for character in name.trim().chars() {
        let character =
            if character.is_control() || matches!(character, '/' | '\\' | '`' | ':' | '\0') {
                '_'
            } else {
                character
            };
        if safe.len().saturating_add(character.len_utf8()) > 180 {
            break;
        }
        safe.push(character);
    }
    if safe.is_empty() || matches!(safe.as_str(), "." | "..") {
        "artifact".to_string()
    } else {
        safe
    }
}

fn artifact_error(detail: &str) -> Error {
    Error::Malformed {
        harness: claude_code::ClaudeCode::NAME,
        detail: detail.to_string(),
    }
}

#[cfg(feature = "opencode")]
fn write_cursor_desktop(common: &Transcript<Common>, root: Option<&Path>) -> Result<Written> {
    let store = match root {
        Some(dir) => cursor_desktop::CursorDesktopStore::new(dir.to_path_buf()),
        None => required(cursor_desktop::CursorDesktopStore::default_root())?,
    };
    let prepared = materialize_artifacts(common, &store.user_dir.join("txcript-artifacts"))?;
    let native = cursor_desktop::CursorDesktop::from_common(&prepared)?;
    let saved = store.save(&native)?;
    Ok(Written {
        id: saved.id,
        location: store.db_display(),
    })
}

#[cfg(not(feature = "opencode"))]
fn write_cursor_desktop(_: &Transcript<Common>, _: Option<&Path>) -> Result<Written> {
    Err(Error::Unconvertible {
        harness: "cursor_desktop",
        detail: "Cursor desktop support not compiled in (enable the `opencode` feature)"
            .to_string(),
    })
}

#[cfg(feature = "opencode")]
fn write_opencode(common: &Transcript<Common>) -> Result<Written> {
    let store = required(opencode::OpenCodeStore::default_db())?;
    let parent = store
        .db_path
        .parent()
        .ok_or_else(|| artifact_error("OpenCode database has no parent directory"))?;
    let prepared = materialize_artifacts(common, &parent.join("txcript-artifacts"))?;
    let native = opencode::OpenCode::from_common(&prepared)?;
    let saved = store.save(&native)?;
    Ok(Written {
        id: saved.id,
        location: "imported via `opencode import`".to_string(),
    })
}

#[cfg(not(feature = "opencode"))]
fn write_opencode(_: &Transcript<Common>) -> Result<Written> {
    Err(Error::Unconvertible {
        harness: "opencode",
        detail: "opencode support not compiled in (enable the `opencode` feature)".to_string(),
    })
}

/// The command that resumes session `id` in `harness` — `(binary, args)`,
/// for the caller to exec or spawn. Overridable per harness with
/// `TRANSCRIPT_<HARNESS>_RESUME_CMD`, a template where `{id}` is substituted
/// (e.g. `TRANSCRIPT_CODEX_RESUME_CMD="codex resume {id}"`).
#[must_use]
pub fn resume_command(harness: HarnessId, id: &str) -> (String, Vec<String>) {
    let key = format!(
        "TRANSCRIPT_{}_RESUME_CMD",
        harness.as_str().to_ascii_uppercase()
    );
    let overridden = std::env::var(&key)
        .ok()
        .and_then(|template| apply_resume_template(&template, id));
    overridden.unwrap_or_else(|| {
        let id = id.to_string();
        match harness {
            HarnessId::ClaudeCode => ("claude".into(), vec!["--resume".into(), id]),
            // Source-only harnesses: the CLI refuses before this fallback.
            HarnessId::ClaudeChat
            | HarnessId::CoworkRemote
            | HarnessId::ChatGpt
            | HarnessId::Simple
            | HarnessId::GrokBot => ("txcript".into(), Vec::new()),
            HarnessId::Codex => ("codex".into(), vec!["resume".into(), id]),
            HarnessId::OpenCode => ("opencode".into(), vec!["--session".into(), id]),
            HarnessId::Pi => ("pi".into(), vec!["--session".into(), id]),
            HarnessId::Campfire => ("campfire".into(), vec!["--session".into(), id]),
            HarnessId::Cursor => ("agent".into(), vec![format!("--resume={id}")]),
            // No per-session CLI entry point: `cursor` opens the IDE, where
            // the session is in the Agents sidebar.
            HarnessId::CursorDesktop => ("cursor".into(), Vec::new()),
            HarnessId::Grok => ("grok".into(), vec!["--resume".into(), id]),
            HarnessId::Fx => ("fx".into(), vec!["--resume".into(), id]),
            HarnessId::Hermes => ("hermes".into(), vec!["--resume".into(), id]),
            HarnessId::Amp => ("amp".into(), vec!["threads".into(), "continue".into(), id]),
            HarnessId::Antigravity => ("agy".into(), vec![format!("--conversation={id}")]),
            // No per-session entry point: the Claude desktop app lists the
            // session under Cowork once it restarts or rescans.
            HarnessId::Cowork if cfg!(target_os = "macos") => {
                ("open".into(), vec!["-a".into(), "Claude".into()])
            }
            HarnessId::Cowork => ("Claude".into(), Vec::new()),
        }
    })
}

/// Expand a `TRANSCRIPT_<HARNESS>_RESUME_CMD` template into `(binary, args)`.
///
/// The template is split into argv entries *before* `{id}` is substituted:
/// the id comes from the session file, so an id containing whitespace must
/// stay a single argument rather than becoming extra flags. Empty templates
/// expand to nothing (the override is ignored).
fn apply_resume_template(template: &str, id: &str) -> Option<(String, Vec<String>)> {
    let mut parts = template
        .split_whitespace()
        .map(|part| part.replace("{id}", id))
        .collect::<Vec<_>>()
        .into_iter();
    parts.next().map(|bin| (bin, parts.collect()))
}

fn required<S>(store: Option<S>) -> Result<S> {
    store.ok_or_else(|| {
        Error::Io(std::io::Error::other(
            "no home directory; use the harness Store directly with an explicit root",
        ))
    })
}

fn mismatch(harness: HarnessId) -> Error {
    Error::Malformed {
        harness: "local",
        detail: format!("locator does not belong to {harness}"),
    }
}

#[cfg(test)]
mod live_remote_gate_tests {
    use super::{HarnessId, discover_scoped, discover_with};

    #[test]
    fn aggregate_discovery_never_reaches_claude_chat() {
        let mut scanned = Vec::new();
        let sessions = discover_with(|harness, _| scanned.push(harness));
        assert!(!scanned.contains(&HarnessId::ClaudeChat));
        assert!(!scanned.contains(&HarnessId::CoworkRemote));
        assert!(!scanned.contains(&HarnessId::ChatGpt));
        assert!(sessions.iter().all(|s| s.harness != HarnessId::ClaudeChat));
        assert!(
            sessions
                .iter()
                .all(|s| s.harness != HarnessId::CoworkRemote)
        );
        assert!(sessions.iter().all(|s| s.harness != HarnessId::ChatGpt));
    }

    #[test]
    fn an_omitted_from_never_yields_live_web_sessions() {
        let sessions = discover_scoped(None).unwrap_or_else(|e| panic!("{e}"));
        assert!(sessions.iter().all(|s| s.harness != HarnessId::ClaudeChat));
        assert!(
            sessions
                .iter()
                .all(|s| s.harness != HarnessId::CoworkRemote)
        );
        assert!(sessions.iter().all(|s| s.harness != HarnessId::ChatGpt));
    }

    #[test]
    fn another_harness_as_from_never_yields_live_web_sessions() {
        let sessions = discover_scoped(Some(HarnessId::Codex)).unwrap_or_else(|e| panic!("{e}"));
        assert!(sessions.iter().all(|s| s.harness == HarnessId::Codex));
    }
}

#[cfg(test)]
mod resume_template_tests {
    use super::apply_resume_template;

    #[test]
    fn id_is_substituted_after_argv_splitting() {
        let (bin, args) =
            apply_resume_template("claude --resume {id}", "abc --dangerously-skip-permissions")
                .unwrap_or_else(|| panic!("template expands"));
        assert_eq!(bin, "claude");
        // The whole id — spaces, injected flag and all — is one argument.
        assert_eq!(
            args,
            vec![
                "--resume".to_string(),
                "abc --dangerously-skip-permissions".to_string()
            ]
        );
    }

    #[test]
    fn id_embedded_in_a_flag_stays_one_argument() {
        let (bin, args) = apply_resume_template("agent --resume={id}", "a b c")
            .unwrap_or_else(|| panic!("template expands"));
        assert_eq!(bin, "agent");
        assert_eq!(args, vec!["--resume=a b c".to_string()]);
    }

    #[test]
    fn empty_template_expands_to_nothing() {
        assert!(apply_resume_template("   ", "id").is_none());
    }

    #[cfg(any(feature = "opencode", feature = "hermes"))]
    #[test]
    fn id_locator_location_formats_cleanly() {
        let session = super::Session {
            harness: super::HarnessId::Hermes,
            meta: super::Meta {
                id: "sess-1".to_string(),
                timestamp: chrono::Utc::now(),
                cwd: None,
                git_branch: None,
                title: None,
                cli_version: None,
                model: None,
                lineage: None,
            },
            updated_at: None,
            locator: super::Locator::Id("sess-1".to_string()),
        };
        assert_eq!(session.location(), "hermes db session sess-1");
    }
}

#[cfg(test)]
mod sort_tests {
    use super::{HarnessId, Locator, Meta, PathBuf, Session, sort_newest_first};
    use chrono::{DateTime, Utc};

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap_or_else(|e| panic!("{e}"))
    }

    /// A file-backed session; `tag` marks the copy in its path.
    fn session(id: &str, started: &str, updated: Option<&str>, tag: &str) -> Session {
        Session {
            harness: HarnessId::ClaudeCode,
            meta: Meta {
                id: id.to_string(),
                timestamp: at(started),
                cwd: None,
                git_branch: None,
                title: None,
                cli_version: None,
                model: None,
                lineage: None,
            },
            updated_at: updated.map(at),
            locator: Locator::Path(PathBuf::from(tag)),
        }
    }

    fn order(sessions: &[Session]) -> Vec<String> {
        sessions.iter().map(Session::location).collect()
    }

    const START: &str = "2026-01-02T03:04:05Z";

    #[test]
    fn copies_of_one_id_sort_by_newest_file_first_whatever_the_walk_order() {
        let mut sessions = vec![
            session("s", START, Some("2026-01-01T00:00:00Z"), "oldest"),
            session("s", START, Some("2026-01-04T00:00:00Z"), "newest"),
            session("s", START, Some("2026-01-03T00:00:00Z"), "middle"),
        ];
        sort_newest_first(&mut sessions);
        assert_eq!(order(&sessions), ["newest", "middle", "oldest"]);
    }

    #[test]
    fn start_time_still_outranks_file_mtime() {
        let mut sessions = vec![
            session(
                "old",
                "2026-01-01T00:00:00Z",
                Some("2026-02-01T00:00:00Z"),
                "old",
            ),
            session(
                "new",
                "2026-01-02T00:00:00Z",
                Some("2026-01-02T00:00:00Z"),
                "new",
            ),
        ];
        sort_newest_first(&mut sessions);
        assert_eq!(order(&sessions), ["new", "old"]);
    }

    #[test]
    fn a_known_mtime_beats_a_missing_one_and_ties_keep_discovery_order() {
        let mut sessions = vec![
            session("s", START, None, "none-1"),
            session("s", START, Some("2026-01-01T00:00:00Z"), "tie-1"),
            session("s", START, None, "none-2"),
            session("s", START, Some("2026-01-01T00:00:00Z"), "tie-2"),
        ];
        sort_newest_first(&mut sessions);
        assert_eq!(order(&sessions), ["tie-1", "tie-2", "none-1", "none-2"]);
    }
}


#[cfg(all(test, feature = "opencode"))]
mod antigravity_discovery_tests {
    use super::*;
    use crate::harness::antigravity::{
        Antigravity, AntigravityDb, AntigravityStore, KeyedBlobRow, StepRow, TrajectoryMetaRow,
    };
    use crate::TextCodec;

    fn write_session(store: &AntigravityStore, id: &str, started: &str, cwd: &str, msg: &str) -> PathBuf {
        fn pb_varint(out: &mut Vec<u8>, mut value: u64) {
            while value >= 0x80 {
                out.push(u8::try_from(value & 0x7f).unwrap_or(0) | 0x80);
                value >>= 7;
            }
            out.push(u8::try_from(value).unwrap_or(0));
        }
        fn pb_bytes(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
            pb_varint(out, (field << 3) | 2);
            pb_varint(out, bytes.len() as u64);
            out.extend(bytes);
        }
        fn pb_field(out: &mut Vec<u8>, field: u64, value: u64) {
            pb_varint(out, field << 3);
            pb_varint(out, value);
        }
        let dt: DateTime<Utc> = started.parse().unwrap_or_else(|e| panic!("{e}"));
        let mut ts_buf = Vec::new();
        pb_field(&mut ts_buf, 1, u64::try_from(dt.timestamp()).unwrap_or(0));
        let mut meta_buf = Vec::new();
        pb_bytes(&mut meta_buf, 1, &ts_buf);
        pb_field(&mut meta_buf, 3, 4);

        let mut user = Vec::new();
        pb_bytes(&mut user, 2, msg.as_bytes());
        let mut payload = Vec::new();
        pb_field(&mut payload, 1, 14);
        pb_field(&mut payload, 4, 3);
        pb_bytes(&mut payload, 5, &meta_buf);
        pb_bytes(&mut payload, 19, &user);

        let mut ws = Vec::new();
        let uri = format!("file://{cwd}");
        pb_bytes(&mut ws, 1, uri.as_bytes());
        let mut main_blob = Vec::new();
        pb_bytes(&mut main_blob, 1, &ws);
        pb_bytes(&mut main_blob, 2, &ts_buf);
        pb_bytes(&mut main_blob, 6, id.as_bytes());

        let db = AntigravityDb {
            trajectory_meta: vec![TrajectoryMetaRow {
                trajectory_id: format!("traj-{id}"),
                cascade_id: id.into(),
                trajectory_type: 4,
                source: 17,
            }],
            steps: vec![StepRow {
                idx: 0,
                step_type: 14,
                status: 3,
                has_subtrajectory: false,
                metadata: meta_buf,
                error_details: Vec::new(),
                permissions: Vec::new(),
                task_details: Vec::new(),
                render_info: Vec::new(),
                step_payload: payload,
                step_format: 0,
            }],
            gen_metadata: Vec::new(),
            executor_metadata: Vec::new(),
            parent_references: Vec::new(),
            battle_mode_infos: Vec::new(),
            trajectory_metadata_blob: vec![KeyedBlobRow {
                id: "main".into(),
                data: main_blob,
            }],
            transcript: None,
            transcript_full: None,
        };
        let json = serde_json::to_string(&db).unwrap_or_else(|e| panic!("{e}"));
        let transcript = Antigravity::from_text(&json).unwrap_or_else(|e| panic!("{e}"));
        store.save(&transcript).unwrap_or_else(|e| panic!("{e}")).reference
    }

    #[test]
    fn multi_root_scan_deduplicates_by_id_and_applies_filters() {
        let cli_dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let desk_dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let cli = AntigravityStore::new(cli_dir.path());
        let desk = AntigravityStore::new(desk_dir.path());

        write_session(&cli, "shared-id", "2026-12-01T10:00:00Z", "/repo/a", "from cli");
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_session(&desk, "shared-id", "2026-12-01T10:00:00Z", "/repo/a", "from desktop newer");
        write_session(&desk, "desk-only", "2026-12-02T10:00:00Z", "/repo/b", "desktop session");
        write_session(&cli, "cli-old", "2026-11-01T10:00:00Z", "/repo/a", "old cli");

        let mut all = Vec::new();
        scan_antigravity_roots(&[cli.clone(), desk.clone()], &mut all);
        sort_newest_first(&mut all);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].meta.id, "desk-only");
        assert_eq!(all[1].meta.id, "shared-id");
        assert_eq!(all[1].meta.title.as_deref(), Some("from desktop newer"));
        assert_eq!(all[2].meta.id, "cli-old");

        let filtered = discover_antigravity_from_roots_limited(
            &[cli, desk],
            1,
            Some("2026-11-15T00:00:00Z".parse().unwrap_or_else(|e| panic!("{e}"))),
            Some("2026-12-01T23:59:59Z".parse().unwrap_or_else(|e| panic!("{e}"))),
            |cwd| cwd == Some("/repo/a"),
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].meta.id, "shared-id");
        assert_eq!(filtered[0].meta.title.as_deref(), Some("from desktop newer"));
    }

    #[test]
    fn default_store_for_rejects_foreign_roots() {
        let foreign = PathBuf::from("/tmp/not-antigravity/conversations/abc.db");
        assert!(AntigravityStore::default_store_for(&foreign).is_none());
    }
}
