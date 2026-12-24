//! Pure HTTP/JSON client for Tencent's official WeChat ClawBot / iLink Bot API
//! (`https://ilinkai.weixin.qq.com`).
//!
//! Uses outbound HTTPS long-polling (`POST /ilink/bot/getupdates`) so desktop AIO instances
//! receive WeChat messages with zero public IP, zero reverse proxy, and zero unofficial hooks.

use std::fmt;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub const DEFAULT_ILINK_BASE_URL: &str = "https://ilinkai.weixin.qq.com";
const ILINK_CHANNEL_VERSION: &str = env!("CARGO_PKG_VERSION");
const ILINK_BOT_TYPE: &str = "3";
const ILINK_SESSION_EXPIRED_CODE: i32 = -14;

/// Rendered QR matrix ready for crisp vector/canvas painting in GPUI without external image deps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub modules: Vec<bool>,
}

/// Encodes `content` (e.g. `https://liteapp.weixin.qq.com/q/...`) into a boolean QR module grid.
pub fn encode_qr_matrix(content: &str) -> Result<QrMatrix> {
    let code = qrcode::QrCode::new(content.as_bytes()).context("生成微信绑定二维码失败")?;
    let width = code.width();
    let modules = code
        .to_colors()
        .into_iter()
        .map(|color| matches!(color, qrcode::Color::Dark))
        .collect();
    Ok(QrMatrix { width, modules })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCodeTicket {
    pub qrcode: String,
    pub qrcode_img_content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeixinBindingCredentials {
    pub bot_token: String,
    pub base_url: String,
    pub ilink_bot_id: String,
    pub ilink_user_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrPollStatus {
    Wait,
    Scanned,
    Confirmed(WeixinBindingCredentials),
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IlinkIncomingMessage {
    pub from_user_id: String,
    pub context_token: String,
    pub text: String,
    pub message_type: i32,
    /// `true` when the message came from WeChat voice speech-to-text (`type == 3`).
    pub is_voice: bool,
    /// `true` when a voice item arrived without any transcribed text.
    pub voice_without_text: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IlinkUpdatesResponse {
    pub ret: i32,
    pub errcode: Option<i32>,
    pub errmsg: Option<String>,
    pub msgs: Vec<IlinkIncomingMessage>,
    pub get_updates_buf: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IlinkError {
    SessionExpired(String),
    Http(String),
    Protocol(String),
}

impl fmt::Display for IlinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SessionExpired(msg) => write!(f, "微信授权已失效：{msg}"),
            Self::Http(msg) => write!(f, "微信通道网络错误：{msg}"),
            Self::Protocol(msg) => write!(f, "微信通道协议错误：{msg}"),
        }
    }
}

impl std::error::Error for IlinkError {}

/// Stateless HTTP client for iLink Bot API endpoints.
#[derive(Clone)]
pub struct IlinkClient {
    short_http: reqwest::Client,
    poll_http: reqwest::Client,
}

impl IlinkClient {
    pub fn new() -> Result<Self> {
        let short_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .context("初始化微信 HTTP 客户端失败")?;
        let poll_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            .build()
            .context("初始化微信长轮询客户端失败")?;
        Ok(Self {
            short_http,
            poll_http,
        })
    }

    /// Requests a new QR code binding ticket from iLink (`GET /ilink/bot/get_bot_qrcode?bot_type=3`).
    pub async fn fetch_qr_code(&self, base_url: &str) -> Result<QrCodeTicket> {
        let base = normalize_base_url(base_url);
        let url = format!("{base}/ilink/bot/get_bot_qrcode?bot_type={ILINK_BOT_TYPE}");
        let resp = self
            .short_http
            .get(&url)
            .header("iLink-App-ClientVersion", "1")
            .send()
            .await
            .context("请求微信绑定二维码失败，请检查网络连接")?;
        let status = resp.status();
        let body = resp.text().await.context("读取微信二维码响应失败")?;
        if !status.is_success() {
            return Err(anyhow!("请求微信二维码失败 (HTTP {status}): {body}"));
        }
        parse_qr_ticket_response(&body)
    }

    /// Polls QR code scan/confirmation status (`GET /ilink/bot/get_qrcode_status?qrcode=...`).
    pub async fn poll_qr_status(&self, base_url: &str, qrcode: &str) -> Result<QrPollStatus> {
        let base = normalize_base_url(base_url);
        let encoded = percent_encoding::utf8_percent_encode(
            qrcode,
            percent_encoding::NON_ALPHANUMERIC,
        );
        let url = format!("{base}/ilink/bot/get_qrcode_status?qrcode={encoded}");
        let resp = self
            .short_http
            .get(&url)
            .header("iLink-App-ClientVersion", "1")
            .send()
            .await
            .context("轮询微信扫码状态失败")?;
        let status = resp.status();
        let body = resp.text().await.context("读取微信扫码状态失败")?;
        if !status.is_success() {
            return Err(anyhow!("轮询微信扫码状态失败 (HTTP {status}): {body}"));
        }
        parse_qr_poll_response(&body, base)
    }

    /// Long-polls incoming user messages (`POST /ilink/bot/getupdates`).
    pub async fn get_updates(
        &self,
        base_url: &str,
        bot_token: &str,
        cursor: &str,
    ) -> std::result::Result<IlinkUpdatesResponse, IlinkError> {
        let base = normalize_base_url(base_url);
        let url = format!("{base}/ilink/bot/getupdates");
        let headers = build_auth_headers(bot_token)?;
        let payload = json!({
            "get_updates_buf": cursor,
            "base_info": {
                "channel_version": ILINK_CHANNEL_VERSION,
            }
        });
        let resp = self
            .poll_http
            .post(&url)
            .headers(headers)
            .json(&payload)
            .send()
            .await
            .map_err(|err| IlinkError::Http(err.to_string()))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|err| IlinkError::Http(err.to_string()))?;
        if !status.is_success() {
            return Err(IlinkError::Http(format!("HTTP {status}: {body}")));
        }
        parse_updates_response(&body)
    }

    /// Sends a plain-text reply back to `to_user_id` bound to `context_token`
    /// (`POST /ilink/bot/sendmessage`).
    pub async fn send_text_message(
        &self,
        base_url: &str,
        bot_token: &str,
        to_user_id: &str,
        context_token: &str,
        text: &str,
    ) -> std::result::Result<(), IlinkError> {
        let base = normalize_base_url(base_url);
        let url = format!("{base}/ilink/bot/sendmessage");
        let headers = build_auth_headers(bot_token)?;
        let payload = build_send_text_payload(to_user_id, context_token, text);
        let resp = self
            .short_http
            .post(&url)
            .headers(headers)
            .json(&payload)
            .send()
            .await
            .map_err(|err| IlinkError::Http(err.to_string()))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|err| IlinkError::Http(err.to_string()))?;
        if !status.is_success() {
            return Err(IlinkError::Http(format!("HTTP {status}: {body}")));
        }
        check_api_error_body(&body)
    }
}

pub fn normalize_base_url(raw: &str) -> &str {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        DEFAULT_ILINK_BASE_URL
    } else {
        trimmed
    }
}

/// Generates the dynamic `X-WECHAT-UIN` anti-replay header: Base64 of a random u32 decimal string.
pub fn generate_wechat_uin() -> String {
    let bytes = Uuid::new_v4();
    let b = bytes.as_bytes();
    let num = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    base64::engine::general_purpose::STANDARD.encode(num.to_string().as_bytes())
}

fn build_auth_headers(bot_token: &str) -> std::result::Result<HeaderMap, IlinkError> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        HeaderName::from_static("authorizationtype"),
        HeaderValue::from_static("ilink_bot_token"),
    );
    let bearer = HeaderValue::from_str(&format!("Bearer {}", bot_token.trim()))
        .map_err(|err| IlinkError::Protocol(format!("无效的 bot_token: {err}")))?;
    headers.insert(AUTHORIZATION, bearer);
    let uin = HeaderValue::from_str(&generate_wechat_uin())
        .map_err(|err| IlinkError::Protocol(err.to_string()))?;
    headers.insert(HeaderName::from_static("x-wechat-uin"), uin);
    Ok(headers)
}

#[derive(Serialize)]
struct SendMessageEnvelope<'a> {
    msg: OutboundMsg<'a>,
    base_info: BaseInfo<'a>,
}

#[derive(Serialize)]
struct OutboundMsg<'a> {
    from_user_id: &'a str,
    to_user_id: &'a str,
    client_id: String,
    message_type: i32,
    message_state: i32,
    context_token: &'a str,
    item_list: Vec<OutboundItem<'a>>,
}

#[derive(Serialize)]
struct OutboundItem<'a> {
    #[serde(rename = "type")]
    item_type: i32,
    text_item: OutboundTextItem<'a>,
}

#[derive(Serialize)]
struct OutboundTextItem<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct BaseInfo<'a> {
    channel_version: &'a str,
}

fn build_send_text_payload<'a>(
    to_user_id: &'a str,
    context_token: &'a str,
    text: &'a str,
) -> SendMessageEnvelope<'a> {
    SendMessageEnvelope {
        msg: OutboundMsg {
            from_user_id: "",
            to_user_id,
            client_id: Uuid::new_v4().to_string(),
            message_type: 2,
            message_state: 2,
            context_token,
            item_list: vec![OutboundItem {
                item_type: 1,
                text_item: OutboundTextItem { text },
            }],
        },
        base_info: BaseInfo {
            channel_version: ILINK_CHANNEL_VERSION,
        },
    }
}

#[derive(Deserialize)]
struct RawQrTicket {
    #[serde(default)]
    qrcode: String,
    #[serde(default)]
    qrcode_img_content: String,
}

pub(crate) fn parse_qr_ticket_response(body: &str) -> Result<QrCodeTicket> {
    let raw: RawQrTicket =
        serde_json::from_str(body).context("解析微信二维码响应 JSON 失败")?;
    if raw.qrcode.trim().is_empty() || raw.qrcode_img_content.trim().is_empty() {
        return Err(anyhow!("微信二维码响应缺少 qrcode 或 qrcode_img_content: {body}"));
    }
    Ok(QrCodeTicket {
        qrcode: raw.qrcode,
        qrcode_img_content: raw.qrcode_img_content,
    })
}

#[derive(Deserialize)]
struct RawQrPoll {
    #[serde(default)]
    status: String,
    #[serde(default)]
    bot_token: String,
    #[serde(default)]
    baseurl: String,
    #[serde(default)]
    ilink_bot_id: String,
    #[serde(default)]
    ilink_user_id: String,
}

pub(crate) fn parse_qr_poll_response(body: &str, fallback_base_url: &str) -> Result<QrPollStatus> {
    let raw: RawQrPoll =
        serde_json::from_str(body).context("解析微信扫码状态 JSON 失败")?;
    match raw.status.trim().to_ascii_lowercase().as_str() {
        "" | "wait" | "waiting" => Ok(QrPollStatus::Wait),
        // Tencent iLink uses `"scaned"` (single 'n'); accept both spellings explicitly.
        "scaned" | "scanned" => Ok(QrPollStatus::Scanned),
        "expired" => Ok(QrPollStatus::Expired),
        "confirmed" => {
            if raw.bot_token.trim().is_empty() {
                return Err(anyhow!("微信已确认登录，但未返回 bot_token"));
            }
            let base_url = normalize_base_url(if raw.baseurl.trim().is_empty() {
                fallback_base_url
            } else {
                &raw.baseurl
            })
            .to_owned();
            Ok(QrPollStatus::Confirmed(WeixinBindingCredentials {
                bot_token: raw.bot_token,
                base_url,
                ilink_bot_id: raw.ilink_bot_id,
                ilink_user_id: raw.ilink_user_id,
            }))
        }
        other => Err(anyhow!("未知的微信扫码状态：{other}")),
    }
}

pub(crate) fn parse_updates_response(
    body: &str,
) -> std::result::Result<IlinkUpdatesResponse, IlinkError> {
    let root: Value = serde_json::from_str(body)
        .map_err(|err| IlinkError::Protocol(format!("解析 getupdates 响应失败: {err}")))?;
    let ret = root.get("ret").and_then(Value::as_i64).unwrap_or(0) as i32;
    let errcode = root.get("errcode").and_then(Value::as_i64).map(|v| v as i32);
    let errmsg = root
        .get("errmsg")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if ret == ILINK_SESSION_EXPIRED_CODE || errcode == Some(ILINK_SESSION_EXPIRED_CODE) {
        return Err(IlinkError::SessionExpired(
            errmsg.unwrap_or_else(|| "会话凭证已过期 (ret=-14)，请重新扫码绑定".to_owned()),
        ));
    }
    if ret != 0 || errcode.is_some_and(|c| c != 0) {
        return Err(IlinkError::Protocol(format!(
            "getupdates 返回错误 ret={ret}, errcode={errcode:?}, errmsg={errmsg:?}"
        )));
    }

    let get_updates_buf = root
        .get("get_updates_buf")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    let mut msgs = Vec::new();
    if let Some(arr) = root.get("msgs").and_then(Value::as_array) {
        for msg in arr {
            let message_type = msg
                .get("message_type")
                .and_then(Value::as_i64)
                .unwrap_or(1) as i32;
            // Only process incoming user messages (type 1); ignore bot echoes (type 2).
            if message_type == 2 {
                continue;
            }
            let from_user_id = msg
                .get("from_user_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let context_token = msg
                .get("context_token")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let (text, is_voice, voice_without_text) = extract_message_content(msg);
            if !from_user_id.is_empty() && (!text.trim().is_empty() || voice_without_text) {
                msgs.push(IlinkIncomingMessage {
                    from_user_id,
                    context_token,
                    text,
                    message_type,
                    is_voice,
                    voice_without_text,
                });
            }
        }
    }

    Ok(IlinkUpdatesResponse {
        ret,
        errcode,
        errmsg,
        msgs,
        get_updates_buf,
    })
}

/// Extracts plain text from either `type=1` (`text_item.text`) or `type=3` voice
/// speech-to-text (`voice_item.text`). Returns `(text, is_voice, voice_without_text)`.
fn extract_message_content(msg: &Value) -> (String, bool, bool) {
    let mut parts: Vec<&str> = Vec::new();
    let mut saw_voice = false;

    if let Some(items) = msg.get("item_list").and_then(Value::as_array) {
        for item in items {
            let item_type = item.get("type").and_then(Value::as_i64).unwrap_or(1);
            match item_type {
                1 => {
                    if let Some(t) = item
                        .get("text_item")
                        .and_then(|ti| ti.get("text"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        parts.push(t);
                    }
                }
                3 => {
                    saw_voice = true;
                    if let Some(t) = item
                        .get("voice_item")
                        .and_then(|vi| vi.get("text"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        parts.push(t);
                    }
                }
                _ => {}
            }
        }
        if !parts.is_empty() {
            return (parts.join("\n"), saw_voice, false);
        }
        if saw_voice {
            return (String::new(), true, true);
        }
    }

    if let Some(t) = msg
        .get("text_item")
        .and_then(|ti| ti.get("text"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return (t.to_owned(), false, false);
    }
    if let Some(voice) = msg.get("voice_item") {
        let t = voice
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        return if t.is_empty() {
            (String::new(), true, true)
        } else {
            (t.to_owned(), true, false)
        };
    }

    (String::new(), false, false)
}

fn check_api_error_body(body: &str) -> std::result::Result<(), IlinkError> {
    if body.trim().is_empty() {
        return Ok(());
    }
    let Ok(root) = serde_json::from_str::<Value>(body) else {
        return Ok(());
    };
    let ret = root.get("ret").and_then(Value::as_i64).unwrap_or(0) as i32;
    let errcode = root.get("errcode").and_then(Value::as_i64).map(|v| v as i32);
    let errmsg = root
        .get("errmsg")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if ret == ILINK_SESSION_EXPIRED_CODE || errcode == Some(ILINK_SESSION_EXPIRED_CODE) {
        return Err(IlinkError::SessionExpired(
            errmsg.unwrap_or_else(|| "会话凭证已过期 (ret=-14)".to_owned()),
        ));
    }
    if ret != 0 || errcode.is_some_and(|c| c != 0) {
        return Err(IlinkError::Protocol(format!(
            "sendmessage 失败 ret={ret}, errcode={errcode:?}, errmsg={errmsg:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qr_ticket_and_all_poll_statuses() {
        let ticket = parse_qr_ticket_response(
            r#"{"qrcode":"qrc_123","qrcode_img_content":"https://liteapp.weixin.qq.com/q/abc"}"#,
        )
        .unwrap();
        assert_eq!(ticket.qrcode, "qrc_123");
        assert!(ticket.qrcode_img_content.starts_with("https://liteapp.weixin.qq.com/"));

        assert_eq!(
            parse_qr_poll_response(r#"{"status":"wait"}"#, DEFAULT_ILINK_BASE_URL).unwrap(),
            QrPollStatus::Wait
        );
        assert_eq!(
            parse_qr_poll_response(r#"{"status":"scaned"}"#, DEFAULT_ILINK_BASE_URL).unwrap(),
            QrPollStatus::Scanned
        );
        assert_eq!(
            parse_qr_poll_response(r#"{"status":"expired"}"#, DEFAULT_ILINK_BASE_URL).unwrap(),
            QrPollStatus::Expired
        );
        let confirmed = parse_qr_poll_response(
            r#"{"status":"confirmed","bot_token":"tok_abc","baseurl":"https://ilinkai.weixin.qq.com/","ilink_bot_id":"bot1","ilink_user_id":"user1@im.wechat"}"#,
            DEFAULT_ILINK_BASE_URL,
        )
        .unwrap();
        assert_eq!(
            confirmed,
            QrPollStatus::Confirmed(WeixinBindingCredentials {
                bot_token: "tok_abc".into(),
                base_url: "https://ilinkai.weixin.qq.com".into(),
                ilink_bot_id: "bot1".into(),
                ilink_user_id: "user1@im.wechat".into(),
            })
        );
    }

    #[test]
    fn parses_getupdates_item_list_and_detects_session_expiry() {
        let ok = parse_updates_response(
            r#"{
                "ret": 0,
                "get_updates_buf": "cursor_42",
                "msgs": [
                    {
                        "from_user_id": "u1@im.wechat",
                        "context_token": "ctx_9",
                        "message_type": 1,
                        "item_list": [{"type": 1, "text_item": {"text": "帮我看看 git status"}}]
                    },
                    {
                        "from_user_id": "bot@im.wechat",
                        "context_token": "ctx_9",
                        "message_type": 2,
                        "item_list": [{"type": 1, "text_item": {"text": "echo ignored"}}]
                    }
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(ok.get_updates_buf, "cursor_42");
        assert_eq!(ok.msgs.len(), 1);
        assert_eq!(ok.msgs[0].text, "帮我看看 git status");
        assert_eq!(ok.msgs[0].context_token, "ctx_9");

        let expired = parse_updates_response(r#"{"ret":-14,"errmsg":"session expired"}"#);
        assert!(matches!(expired, Err(IlinkError::SessionExpired(_))));

        // Voice item with speech-to-text transcription and voice item without text
        let voice = parse_updates_response(
            r#"{
                "ret": 0,
                "get_updates_buf": "cursor_43",
                "msgs": [
                    {
                        "from_user_id": "u1@im.wechat",
                        "context_token": "ctx_10",
                        "message_type": 1,
                        "item_list": [{"type": 3, "voice_item": {"text": "帮我看下金融项目跑完了没"}}]
                    },
                    {
                        "from_user_id": "u1@im.wechat",
                        "context_token": "ctx_11",
                        "message_type": 1,
                        "item_list": [{"type": 3, "voice_item": {}}]
                    }
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(voice.msgs.len(), 2);
        assert!(voice.msgs[0].is_voice);
        assert!(!voice.msgs[0].voice_without_text);
        assert_eq!(voice.msgs[0].text, "帮我看下金融项目跑完了没");
        assert!(voice.msgs[1].is_voice);
        assert!(voice.msgs[1].voice_without_text);
    }

    #[test]
    fn generates_valid_base64_uin_and_qr_matrix() {
        let uin = generate_wechat_uin();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(uin.as_bytes())
            .unwrap();
        let as_str = std::str::from_utf8(&decoded).unwrap();
        assert!(as_str.parse::<u32>().is_ok());

        let matrix = encode_qr_matrix("https://liteapp.weixin.qq.com/q/test123").unwrap();
        assert!(matrix.width >= 21);
        assert_eq!(matrix.modules.len(), matrix.width * matrix.width);
    }
}
