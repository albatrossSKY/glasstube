use std::sync::atomic::{AtomicBool, Ordering};

use gt_auth::sapisid::{DESKTOP_USER_AGENT, YTM_ORIGIN};
use gt_auth::{apply_set_cookie_headers, build_innertube_headers};
use gt_core::{
    AuthSession, DetailPage, FeedPage, LibraryTab, LikeRating, PlaylistPrivacy, SearchFilter,
    SearchPage, TrackComment, WatchPlaylist,
};
use parking_lot::RwLock;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ORIGIN, REFERER, USER_AGENT};
use serde_json::{Map, Value, json};

use crate::InnerTubeError;
use crate::next::parse_watch_playlist;
use crate::parser::{
    parse_detail_page, parse_feed_page, parse_search_page, parse_search_suggestions,
};

const INNERTUBE_BASE: &str = "https://music.youtube.com/youtubei/v1";
const WEB_REMIX_VERSION: &str = "1.20260101.01.00";

/// Full `WEB_REMIX` YouTube Music InnerTube API client supporting both authenticated
/// sessions (two-way library sync) and anonymous public discovery.
#[derive(Debug)]
pub struct InnerTubeClient {
    http: reqwest::Client,
    session: RwLock<Option<AuthSession>>,
    session_dirty: AtomicBool,
    visitor_data: RwLock<Option<String>>,
    hl: String,
    gl: String,
}

impl InnerTubeClient {
    pub fn new(http: reqwest::Client, session: Option<AuthSession>) -> Self {
        let initial_visitor = session.as_ref().and_then(|s| s.visitor_data.clone());
        Self {
            http,
            session: RwLock::new(session),
            session_dirty: AtomicBool::new(false),
            visitor_data: RwLock::new(initial_visitor),
            hl: "en".to_string(),
            gl: "US".to_string(),
        }
    }

    pub fn set_session(&self, session: Option<AuthSession>) {
        if let Some(v) = session.as_ref().and_then(|s| s.visitor_data.clone()) {
            *self.visitor_data.write() = Some(v);
        } else if session.is_none() {
            *self.visitor_data.write() = None;
        }
        *self.session.write() = session;
        self.session_dirty.store(false, Ordering::Relaxed);
    }

    /// Returns a cloned `AuthSession` if Google rotated any cookies or visitor metadata since
    /// the last persistence flush, clearing the dirty flag so callers can save it to the keyring.
    pub fn take_session_if_dirty(&self) -> Option<AuthSession> {
        if !self.session_dirty.swap(false, Ordering::AcqRel) {
            return None;
        }
        self.session.read().clone()
    }

    pub fn is_authenticated(&self) -> bool {
        self.session.read().is_some()
    }

    fn client_context(&self) -> Value {
        let mut client = Map::new();
        client.insert("clientName".into(), json!("WEB_REMIX"));
        client.insert("clientVersion".into(), json!(WEB_REMIX_VERSION));
        client.insert("hl".into(), json!(self.hl));
        client.insert("gl".into(), json!(self.gl));

        if let Some(visitor) = self.visitor_data.read().as_ref() {
            client.insert("visitorData".into(), json!(visitor));
        }

        json!({ "client": client })
    }

    fn anonymous_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(ORIGIN, HeaderValue::from_static(YTM_ORIGIN));
        headers.insert(
            REFERER,
            HeaderValue::from_static("https://music.youtube.com/"),
        );
        headers.insert(USER_AGENT, HeaderValue::from_static(DESKTOP_USER_AGENT));
        headers.insert(
            HeaderName::from_static("x-origin"),
            HeaderValue::from_static(YTM_ORIGIN),
        );
        headers.insert(
            HeaderName::from_static("x-youtube-client-name"),
            HeaderValue::from_static("67"),
        );
        if let Some(visitor) = self.visitor_data.read().as_ref()
            && let Ok(val) = HeaderValue::from_str(visitor)
        {
            headers.insert(HeaderName::from_static("x-goog-visitor-id"), val);
        }
        headers
    }

    async fn post_json(
        &self,
        endpoint: &str,
        mut payload: Map<String, Value>,
        require_auth: bool,
    ) -> Result<Value, InnerTubeError> {
        let session_opt = self.session.read().clone();
        if require_auth && session_opt.is_none() {
            return Err(InnerTubeError::AuthRequired);
        }

        let headers = match session_opt {
            Some(ref session) => build_innertube_headers(session)?,
            None => self.anonymous_headers(),
        };

        payload.insert("context".into(), self.client_context());

        let url = format!("{INNERTUBE_BASE}/{endpoint}?prettyPrint=false");
        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&Value::Object(payload))
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(InnerTubeError::ApiHttp {
                status: status.as_u16(),
                detail: text.chars().take(240).collect(),
            });
        }

        // Capture any rotated Set-Cookie headers so the live session stays fresh and mark for keyring persistence.
        {
            let mut guard = self.session.write();
            if let Some(sess) = guard.as_mut()
                && apply_set_cookie_headers(sess, resp.headers())
            {
                self.session_dirty.store(true, Ordering::Release);
            }
        }

        let json_val: Value = resp.json().await?;
        if let Some(visitor) = json_val
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            && !visitor.is_empty()
        {
            *self.visitor_data.write() = Some(visitor.to_string());
            let mut guard = self.session.write();
            if let Some(sess) = guard.as_mut()
                && sess.visitor_data.as_deref() != Some(visitor)
            {
                sess.visitor_data = Some(visitor.to_string());
                self.session_dirty.store(true, Ordering::Release);
            }
        }

        Ok(json_val)
    }

    /// Loads the Home feed (`FEmusic_home`), optionally filtered by a mood chip or continuation token.
    pub async fn browse_home(
        &self,
        chip_params: Option<&str>,
        continuation: Option<&str>,
    ) -> Result<FeedPage, InnerTubeError> {
        let mut body = Map::new();
        if let Some(token) = continuation {
            body.insert("continuation".into(), json!(token));
        } else {
            body.insert("browseId".into(), json!("FEmusic_home"));
            if let Some(p) = chip_params {
                body.insert("params".into(), json!(p));
            }
        }
        let val = self.post_json("browse", body, false).await?;
        Ok(parse_feed_page(&val))
    }

    /// Loads the Explore feed (`FEmusic_explore`: New Releases, Charts, Moods & Genres, Podcasts).
    pub async fn browse_explore(
        &self,
        continuation: Option<&str>,
    ) -> Result<FeedPage, InnerTubeError> {
        let mut body = Map::new();
        if let Some(token) = continuation {
            body.insert("continuation".into(), json!(token));
        } else {
            body.insert("browseId".into(), json!("FEmusic_explore"));
        }
        let val = self.post_json("browse", body, false).await?;
        Ok(parse_feed_page(&val))
    }

    /// Loads a signed-in user Library tab (`Playlists`, `Songs`, `Albums`, `Artists`, `History`).
    pub async fn browse_library(
        &self,
        tab: LibraryTab,
        continuation: Option<&str>,
    ) -> Result<FeedPage, InnerTubeError> {
        let mut body = Map::new();
        if let Some(token) = continuation {
            body.insert("continuation".into(), json!(token));
        } else {
            body.insert("browseId".into(), json!(tab.browse_id()));
        }
        let val = self.post_json("browse", body, true).await?;
        Ok(parse_feed_page(&val))
    }

    /// Loads a detail page for an Album (`MPREb_...`), Playlist (`VL...`), Artist (`UC...`), or Mood/Genre.
    pub async fn browse_detail(
        &self,
        browse_id: &str,
        params: Option<&str>,
        continuation: Option<&str>,
    ) -> Result<DetailPage, InnerTubeError> {
        let mut body = Map::new();
        if let Some(token) = continuation {
            body.insert("continuation".into(), json!(token));
        } else {
            body.insert("browseId".into(), json!(browse_id));
            if let Some(p) = params {
                body.insert("params".into(), json!(p));
            }
        }
        let val = self.post_json("browse", body, false).await?;
        Ok(parse_detail_page(browse_id, &val))
    }

    /// Executes a YouTube Music search with optional category filter and pagination.
    pub async fn search(
        &self,
        query: &str,
        filter: SearchFilter,
        continuation: Option<&str>,
    ) -> Result<SearchPage, InnerTubeError> {
        let mut body = Map::new();
        if let Some(token) = continuation {
            body.insert("continuation".into(), json!(token));
        } else {
            body.insert("query".into(), json!(query));
            if let Some(params) = filter.innertube_params() {
                body.insert("params".into(), json!(params));
            }
        }
        let val = self.post_json("search", body, false).await?;
        Ok(parse_search_page(query, filter, &val))
    }

    /// Fetches live autocomplete suggestions for the Search bar.
    pub async fn search_suggestions(&self, query: &str) -> Result<Vec<String>, InnerTubeError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut body = Map::new();
        body.insert("input".into(), json!(query));
        let val = self
            .post_json("music/get_search_suggestions", body, false)
            .await?;
        Ok(parse_search_suggestions(&val))
    }

    // --- Two-Way Library & Playlist Mutations ---

    /// Likes, dislikes, or clears rating for a song/video on YouTube Music.
    pub async fn rate_track(
        &self,
        video_id: &str,
        rating: LikeRating,
    ) -> Result<(), InnerTubeError> {
        let endpoint = match rating {
            LikeRating::Like => "like/like",
            LikeRating::Dislike => "like/dislike",
            LikeRating::Indifferent => "like/removelike",
        };
        let mut body = Map::new();
        body.insert("target".into(), json!({ "videoId": video_id }));
        self.post_json(endpoint, body, true).await?;
        Ok(())
    }

    /// Creates a new playlist synced to the user's YouTube Music account and returns its `playlistId`.
    pub async fn create_playlist(
        &self,
        title: &str,
        description: &str,
        privacy: PlaylistPrivacy,
        video_ids: &[String],
    ) -> Result<String, InnerTubeError> {
        let mut body = Map::new();
        body.insert("title".into(), json!(title));
        body.insert("description".into(), json!(description));
        body.insert("privacyStatus".into(), json!(privacy.api_value()));
        if !video_ids.is_empty() {
            body.insert("videoIds".into(), json!(video_ids));
        }
        let val = self.post_json("playlist/create", body, true).await?;
        let playlist_id = val
            .get("playlistId")
            .and_then(Value::as_str)
            .ok_or_else(|| InnerTubeError::Parse("missing playlistId in create response".into()))?;
        Ok(playlist_id.to_string())
    }

    /// Deletes a user-owned playlist.
    pub async fn delete_playlist(&self, playlist_id: &str) -> Result<(), InnerTubeError> {
        let clean_id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let mut body = Map::new();
        body.insert("playlistId".into(), json!(clean_id));
        self.post_json("playlist/delete", body, true).await?;
        Ok(())
    }

    /// Appends one or more tracks to a user playlist.
    pub async fn add_to_playlist(
        &self,
        playlist_id: &str,
        video_ids: &[String],
    ) -> Result<(), InnerTubeError> {
        let clean_id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let actions: Vec<Value> = video_ids
            .iter()
            .map(|vid| {
                json!({
                    "action": "ACTION_ADD_VIDEO",
                    "addedVideoId": vid,
                    "dedupeOption": "DEDUPE_OPTION_CHECK"
                })
            })
            .collect();
        let mut body = Map::new();
        body.insert("playlistId".into(), json!(clean_id));
        body.insert("actions".into(), Value::Array(actions));
        self.post_json("browse/edit_playlist", body, true).await?;
        Ok(())
    }

    /// Removes a track from a user playlist using its `videoId` and `setVideoId`.
    pub async fn remove_from_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        set_video_id: &str,
    ) -> Result<(), InnerTubeError> {
        let clean_id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let mut body = Map::new();
        body.insert("playlistId".into(), json!(clean_id));
        body.insert(
            "actions".into(),
            json!([{
                "action": "ACTION_REMOVE_VIDEO",
                "removedVideoId": video_id,
                "setVideoId": set_video_id
            }]),
        );
        self.post_json("browse/edit_playlist", body, true).await?;
        Ok(())
    }

    /// Reorders a track inside a user playlist.
    pub async fn move_playlist_track(
        &self,
        playlist_id: &str,
        set_video_id: &str,
        before_set_video_id: Option<&str>,
    ) -> Result<(), InnerTubeError> {
        let clean_id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let mut action = Map::new();
        action.insert("action".into(), json!("ACTION_MOVE_VIDEO_BEFORE"));
        action.insert("setVideoId".into(), json!(set_video_id));
        if let Some(before) = before_set_video_id {
            action.insert("movedSetVideoIdSuccessor".into(), json!(before));
        }
        let mut body = Map::new();
        body.insert("playlistId".into(), json!(clean_id));
        body.insert("actions".into(), Value::Array(vec![Value::Object(action)]));
        self.post_json("browse/edit_playlist", body, true).await?;
        Ok(())
    }

    /// Sends an InnerTube feedback token (Add to / Remove from Library).
    pub async fn send_feedback(&self, feedback_token: &str) -> Result<(), InnerTubeError> {
        let mut body = Map::new();
        body.insert("feedbackTokens".into(), json!([feedback_token]));
        self.post_json("feedback", body, true).await?;
        Ok(())
    }

    /// Subscribes or unsubscribes to an Artist channel (`UC...`).
    pub async fn subscribe_channel(
        &self,
        channel_id: &str,
        subscribe: bool,
    ) -> Result<(), InnerTubeError> {
        let endpoint = if subscribe {
            "subscription/subscribe"
        } else {
            "subscription/unsubscribe"
        };
        let mut body = Map::new();
        body.insert("channelIds".into(), json!([channel_id]));
        self.post_json(endpoint, body, true).await?;
        Ok(())
    }

    /// Fetches the Up Next / Radio queue and dynamic Radio Tuning Chips via `/youtubei/v1/next`.
    pub async fn get_watch_playlist(
        &self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
        params: Option<&str>,
        continuation: Option<&str>,
    ) -> Result<WatchPlaylist, InnerTubeError> {
        let mut body = Map::new();
        if let Some(token) = continuation {
            body.insert("continuation".into(), json!(token));
        } else {
            body.insert("enablePersistentPlaylistPanel".into(), json!(true));
            body.insert("isAudioOnly".into(), json!(true));
            if let Some(vid) = video_id {
                body.insert("videoId".into(), json!(vid));
            }
            let pl = playlist_id
                .map(ToString::to_string)
                .or_else(|| video_id.map(|vid| format!("RDAMVM{vid}")));
            if let Some(pid) = pl {
                body.insert("playlistId".into(), json!(pid));
            }
            if let Some(p) = params {
                body.insert("params".into(), json!(p));
            }
        }
        let val = self.post_json("next", body, false).await?;
        Ok(parse_watch_playlist(&val))
    }

    /// Reports a playback tracking ping (`videostatsPlaybackUrl`) so YouTube Music updates
    /// Recently Played and keeps personalized recommendations accurate.
    pub async fn report_playback_ping(
        &self,
        base_url: &str,
        cpn: &str,
    ) -> Result<(), InnerTubeError> {
        let session_opt = self.session.read().clone();
        let Some(session) = session_opt else {
            return Ok(());
        };
        let headers = build_innertube_headers(&session)?;
        let sep = if base_url.contains('?') { '&' } else { '?' };
        let url = format!("{base_url}{sep}ver=2&c=WEB_REMIX&cver={WEB_REMIX_VERSION}&cpn={cpn}");
        let _ = self.http.get(&url).headers(headers).send().await;
        Ok(())
    }

    /// Fetches official YouTube Music lyrics (plain text + source footer) via `/next` → `/browse`.
    pub async fn fetch_official_lyrics(
        &self,
        video_id: &str,
    ) -> Result<Option<(String, String)>, InnerTubeError> {
        let mut next_body = Map::new();
        next_body.insert("videoId".into(), json!(video_id));
        next_body.insert("enablePersistentPlaylistPanel".into(), json!(true));
        let next_val = self.post_json("next", next_body, false).await?;

        let Some(lyrics_browse_id) = find_lyrics_browse_id(&next_val) else {
            return Ok(None);
        };

        let mut browse_body = Map::new();
        browse_body.insert("browseId".into(), json!(lyrics_browse_id));
        let browse_val = self.post_json("browse", browse_body, false).await?;

        let text = find_shelf_description(&browse_val);
        let footer = find_shelf_footer(&browse_val).unwrap_or_else(|| "YouTube Music".into());
        Ok(text.map(|t| (t, footer)))
    }

    /// Fetches the track/video description text (used for extracting DJ mix / podcast chapters).
    pub async fn fetch_video_description(
        &self,
        video_id: &str,
    ) -> Result<Option<String>, InnerTubeError> {
        let mut body = Map::new();
        body.insert("videoId".into(), json!(video_id));
        let val = self.post_json("player", body, false).await?;
        let desc = val
            .pointer("/videoDetails/shortDescription")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        Ok(desc)
    }

    /// Fetches top YouTube community comments for a video ID via standard WEB `/next` continuation.
    pub async fn fetch_comments(
        &self,
        video_id: &str,
    ) -> Result<Vec<TrackComment>, InnerTubeError> {
        let body = json!({
            "videoId": video_id,
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20260101.00.00",
                    "hl": self.hl,
                    "gl": self.gl
                }
            }
        });
        let resp = self
            .http
            .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
            .headers(self.anonymous_headers())
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(Vec::new());
        }
        let next_val: Value = resp.json().await?;
        let Some(token) = find_comments_continuation(&next_val) else {
            return Ok(Vec::new());
        };

        let cont_body = json!({
            "continuation": token,
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20260101.00.00",
                    "hl": self.hl,
                    "gl": self.gl
                }
            }
        });
        let cont_resp = self
            .http
            .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
            .headers(self.anonymous_headers())
            .json(&cont_body)
            .send()
            .await?;
        if !cont_resp.status().is_success() {
            return Ok(Vec::new());
        }
        let cont_val: Value = cont_resp.json().await?;
        Ok(parse_comments_payload(&cont_val))
    }
}

fn find_lyrics_browse_id(root: &Value) -> Option<String> {
    match root {
        Value::Object(map) => {
            if let Some(bid) = map.get("browseId").and_then(Value::as_str)
                && bid.starts_with("MPLYt_")
            {
                return Some(bid.to_string());
            }
            for child in map.values() {
                if let Some(found) = find_lyrics_browse_id(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_lyrics_browse_id(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_shelf_description(root: &Value) -> Option<String> {
    match root {
        Value::Object(map) => {
            if let Some(shelf) = map.get("musicDescriptionShelfRenderer") {
                return extract_runs_text(shelf.get("description"));
            }
            for child in map.values() {
                if let Some(found) = find_shelf_description(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_shelf_description(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_shelf_footer(root: &Value) -> Option<String> {
    match root {
        Value::Object(map) => {
            if let Some(shelf) = map.get("musicDescriptionShelfRenderer") {
                return extract_runs_text(shelf.get("footer"));
            }
            for child in map.values() {
                if let Some(found) = find_shelf_footer(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_shelf_footer(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_comments_continuation(root: &Value) -> Option<String> {
    match root {
        Value::Object(map) => {
            if map
                .get("sectionIdentifier")
                .and_then(Value::as_str)
                .is_some_and(|s| s == "comment-item-section")
                && let Some(tok) = find_continuation_token(root)
            {
                return Some(tok);
            }
            for child in map.values() {
                if let Some(found) = find_comments_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_comments_continuation(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_continuation_token(root: &Value) -> Option<String> {
    match root {
        Value::Object(map) => {
            if let Some(tok) = root
                .pointer("/continuationCommand/token")
                .and_then(Value::as_str)
            {
                return Some(tok.to_string());
            }
            for child in map.values() {
                if let Some(found) = find_continuation_token(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(found) = find_continuation_token(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_comments_payload(root: &Value) -> Vec<TrackComment> {
    let mut out = Vec::new();
    collect_comment_entities(root, &mut out);
    out.truncate(30);
    out
}

fn collect_comment_entities(root: &Value, out: &mut Vec<TrackComment>) {
    match root {
        Value::Object(map) => {
            if let Some(entity) = map.get("commentEntityPayload") {
                let author = entity
                    .pointer("/author/displayName")
                    .and_then(Value::as_str)
                    .unwrap_or("Listener")
                    .to_string();
                let text = entity
                    .pointer("/properties/content/content")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let published = entity
                    .pointer("/properties/publishedTime")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let likes = entity
                    .pointer("/toolbar/likeCountNotliked")
                    .and_then(Value::as_str)
                    .unwrap_or("0")
                    .to_string();
                if !text.is_empty() {
                    out.push(TrackComment {
                        author,
                        text,
                        published,
                        likes,
                    });
                }
                return;
            }
            for child in map.values() {
                collect_comment_entities(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_comment_entities(child, out);
            }
        }
        _ => {}
    }
}

fn extract_runs_text(node: Option<&Value>) -> Option<String> {
    let node = node?;
    if let Some(simple) = node.get("simpleText").and_then(Value::as_str) {
        let trimmed = simple.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(runs) = node.get("runs").and_then(Value::as_array) {
        let combined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect();
        let trimmed = combined.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}
