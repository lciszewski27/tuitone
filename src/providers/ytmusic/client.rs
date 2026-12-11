//! InnerTube client profiles (VISIONOS, ANDROID_VR, ANDROID_MUSIC,
//! WEB_REMIX, TVHTML5_SIMPLY) and request-context construction.

use super::*;

#[derive(Debug, Clone, Copy)]
pub(super) struct InnertubeClient {
    pub(super) name: &'static str,
    /// X-YouTube-Client-Name (ArchiveTune youtube_clients.json)
    pub(super) client_id: &'static str,
    pub(super) version: &'static str,
    pub(super) user_agent: &'static str,
    /// Extra `client` context fields (osName, deviceMake, sdk version, …),
    /// merged into the InnerTube context verbatim.
    pub(super) extra: &'static [(&'static str, &'static str)],
    /// Supports cookie / SAPISIDHASH authentication (ArchiveTune
    /// `supportsCookieAuthentication`; only WEB_* clients do).
    pub(super) cookie_auth: bool,
    /// Sends `playbackContext.contentPlaybackContext.signatureTimestamp`
    /// (ArchiveTune `useSignatureTimestamp`). YouTube's WEB_REMIX rejects
    /// player requests that omit it with `UNPLAYABLE`.
    pub(super) use_signature_timestamp: bool,
}

pub(super) const ANDROID_MUSIC: InnertubeClient = InnertubeClient {
    name: "ANDROID_MUSIC",
    client_id: "21",
    version: ANDROID_MUSIC_VERSION,
    user_agent: ANDROID_MUSIC_UA,
    extra: &[
        ("osName", "Android"),
        ("osVersion", "15"),
        ("deviceMake", "Google"),
        ("deviceModel", "Pixel 9 Pro"),
        ("androidSdkVersion", "35"),
        ("buildId", "AP4A.250205.002"),
        ("packageName", "com.google.android.apps.youtube.music"),
    ],
    cookie_auth: false,
    // ArchiveTune's ANDROID_MUSIC profile sends signatureTimestamp too.
    use_signature_timestamp: true,
};
pub(super) const WEB_REMIX: InnertubeClient = InnertubeClient {
    name: "WEB_REMIX",
    client_id: "67",
    version: WEB_REMIX_VERSION,
    user_agent: WEB_REMIX_UA,
    extra: &[],
    cookie_auth: true,
    use_signature_timestamp: true,
};
/// meiro `AudioStream` resolves audio anonymously through VISIONOS: it
/// returns direct `url` formats (no PO token, no cipher) for most tracks.
/// Resolved without any auth headers, even when signed in.
pub(super) const VISIONOS: InnertubeClient = InnertubeClient {
    name: "VISIONOS",
    client_id: "101",
    version: "1.02",
    user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
    extra: &[
        ("deviceMake", "Apple"),
        ("deviceModel", "RealityDevice17,1"),
        ("userAgent", "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15"),
        ("osName", "visionOS"),
        ("osVersion", "26.5.23O471"),
    ],
    cookie_auth: false,
    use_signature_timestamp: false,
};
/// ArchiveTune's second anonymous client (Quest 3, ANDROID_VR 1.65.10).
pub(super) const ANDROID_VR: InnertubeClient = InnertubeClient {
    name: "ANDROID_VR",
    client_id: "28",
    version: "1.65.10",
    user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
    extra: &[
        ("osName", "Android"),
        ("osVersion", "12L"),
        ("deviceMake", "Oculus"),
        ("deviceModel", "Quest 3"),
        ("androidSdkVersion", "32"),
        ("buildId", "SQ3A.220605.009.A1"),
        ("packageName", "com.google.android.apps.youtube.vr.oculus"),
    ],
    cookie_auth: false,
    use_signature_timestamp: false,
};
/// Last InnerTube resort (ArchiveTune default order ends with it).
pub(super) const TVHTML5_SIMPLY: InnertubeClient = InnertubeClient {
    name: "TVHTML5_SIMPLY",
    client_id: "75",
    version: "1.0",
    user_agent: "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version",
    extra: &[],
    cookie_auth: false,
    use_signature_timestamp: false,
};

pub(super) fn client_context(client: InnertubeClient, hl: &str, gl: &str) -> Value {
    let mut c = json!({
        "clientName": client.name,
        "clientVersion": client.version,
        "hl": hl,
        "gl": gl,
    });
    for (k, v) in client.extra {
        c[k] = json!(v);
    }
    json!({
        "client": c,
        "user": {"lockedSafetyMode": false}
    })
}
