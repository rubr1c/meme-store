use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Gif,
    Video,
    Text,
    /// A sound (mp3, ogg, wav…).
    Audio,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Gif => "gif",
            Kind::Video => "video",
            Kind::Text => "text",
            Kind::Audio => "audio",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "image" | "img" | "pic" => Some(Kind::Image),
            "gif" => Some(Kind::Gif),
            "video" | "vid" => Some(Kind::Video),
            "text" | "txt" => Some(Kind::Text),
            "audio" | "sound" | "sounds" => Some(Kind::Audio),
            _ => None,
        }
    }

    pub fn is_file(self) -> bool {
        self != Kind::Text
    }
}

/// A grid entry. Paths are absolute so the UI can turn them into asset URLs.
#[derive(Debug, Clone, Serialize)]
pub struct ItemSummary {
    pub id: i64,
    pub kind: Kind,
    pub ext: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
    pub title: String,
    pub source_name: String,
    pub favorite: bool,
    pub media_path: Option<String>,
    pub thumb_path: Option<String>,
    pub text_preview: String,
    pub on_discord: bool,
    /// File size in bytes (0 for text memes).
    pub size: i64,
    /// Pinned to the top of the quick picker.
    pub pinned: bool,
    /// A blank meme to start from in the meme maker.
    pub template: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemTag {
    pub name: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscordRef {
    pub id: i64,
    pub guild_id: String,
    pub channel_id: String,
    pub message_id: String,
    pub attachment_id: String,
    pub filename: String,
    pub cdn_url: String,
    pub url_expires_at: Option<i64>,
    pub origin: String,
    pub posted_at: i64,
    /// Size of the copy on Discord, in bytes.
    pub size: i64,
    /// The copy on Discord is a smaller version (the file was over the upload limit).
    pub shrunk: bool,
}

impl DiscordRef {
    pub fn message_link(&self) -> String {
        format!(
            "https://discord.com/channels/{}/{}/{}",
            self.guild_id, self.channel_id, self.message_id
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemDetail {
    #[serde(flatten)]
    pub summary: ItemSummary,
    pub hash: Option<String>,
    /// Same as `summary.size` (which is what gets sent to the window).
    #[serde(skip_serializing)]
    pub size: i64,
    pub note: String,
    pub text_body: String,
    /// Every folder this meme is in (one stored file, any number of folders).
    pub folders: Vec<ItemFolder>,
    pub tags: Vec<ItemTag>,
    pub ocr_text: Option<String>,
    pub discord: Vec<DiscordRef>,
    /// Where the upload to the vault stands, for a meme with no copy on Discord:
    /// "queued", "running" or "failed" (None: nothing is planned).
    pub upload_state: Option<String>,
    /// Why the upload failed.
    pub upload_error: Option<String>,
    pub created_at: i64,
    pub added_at: i64,
    /// A template's text boxes, as the meme maker wrote them (JSON).
    pub template_layout: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemFolder {
    pub id: i64,
    pub name: String,
    /// Full path for display, e.g. `Discord › #cars`.
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FolderRef {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Folder {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    /// Items directly in this folder (not counting subfolders).
    pub count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TagCount {
    pub id: i64,
    pub name: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSearch {
    pub id: i64,
    pub name: String,
    pub query: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ItemPatch {
    pub title: Option<String>,
    pub note: Option<String>,
    pub text_body: Option<String>,
    pub favorite: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryStats {
    pub items: i64,
    pub images: i64,
    pub gifs: i64,
    pub videos: i64,
    pub texts: i64,
    #[serde(default)]
    pub sounds: i64,
    /// Memes pinned to the top of the quick picker.
    #[serde(default)]
    pub pinned: i64,
    /// Blank memes kept as templates.
    #[serde(default)]
    pub templates: i64,
    pub favorites: i64,
    pub untagged: i64,
    pub unfiled: i64,
    pub on_discord: i64,
    /// Memes with a file (not text memes) that have no copy on Discord.
    #[serde(default)]
    pub not_on_discord: i64,
    pub bytes: i64,
    /// Memes in the trash (not counted in the rest).
    #[serde(default)]
    pub trashed: i64,
}
