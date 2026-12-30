//! WorkBuddy AI (international) OAuth, token renewal, quota, and daily check-in.

use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

use super::codebuddy_cn_oauth::{CheckinResponse, CheckinStatusResponse};
use crate::models::workbuddy::WorkbuddyOAuthStartResponse;

pub(crate) const ORIGIN: &str = "https://www.workbuddy.ai";
const HOST: &str = "www.workbuddy.ai";
const TIMEOUT: Duration = Duration::from_secs(300);
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const START_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const CHECKIN_USER_AGENT: &str = "WorkBuddy/5.12.4";
const CHECKIN_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const CHECKIN_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);

struct PendingLogin {
    id: String,
    state: String,
    client: Client,
    deadline: Instant,
    cancel_tx: watch::Sender<bool>,
    polling: bool,
}

#[derive(Default)]
struct LoginState {
    generation: u64,
    pending: Option<PendingLogin>,
}

static LOGIN: Mutex<LoginState> = Mutex::new(LoginState {
    generation: 0,
    pending: None,
});

fn client() -> Result<Client, String> {
    client_with_connect_timeout(Duration::from_secs(3))
}

fn client_with_connect_timeout(connect_timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .map_err(|error| error.to_string())
}

fn anonymous(request: RequestBuilder) -> RequestBuilder {
    request
        .header("X-No-Authorization", "true")
        .header("X-No-User-Id", "true")
        .header("X-No-Enterprise-Id", "true")
        .header("X-No-Department-Info", "true")
}

async fn request_json(request: RequestBuilder) -> Result<(StatusCode, Value), String> {
    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            "WORKBUDDY_AI_NETWORK_TIMEOUT".to_string()
        } else if e.is_connect() {
            "WORKBUDDY_AI_NETWORK_CONNECTION".to_string()
        } else {
            e.to_string()
        }
    })?;
    let status = response.status();
    let text = response.text().await.map_err(|e| e.to_string())?;
    let body: Value = serde_json::from_str(&text)
        .unwrap_or_else(|_| json!({ "code": -1, "msg": text.chars().take(200).collect::<String>() }));
    Ok((status, body))
}

fn data(status: StatusCode, body: &Value) -> Result<&Value, String> {
    let code = body
        .get("code")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
    if !status.is_success() || matches!(code, Some(c) if c != 0 && c != 200) {
        let msg = body
            .get("msg")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("request failed");
        return Err(format!("WorkBuddy AI HTTP {}: {}", status.as_u16(), msg));
    }
    body.get("data")
        .filter(|v| !v.is_null())
        .ok_or_else(|| "WORKBUDDY_AI_MISSING_DATA".to_string())
}

fn domain(auth: &Value) -> &str {
    auth["domain"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or(HOST)
}

fn token(auth: &Value) -> Result<&str, String> {
    auth["accessToken"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "WORKBUDDY_AI_MISSING_ACCESS_TOKEN".into())
}

fn uid(account: &Value) -> Option<&str> {
    account["uid"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
}

fn normalize_auth(mut auth: Value) -> Value {
    let now = chrono::Utc::now().timestamp_millis();
    auth["lastRefreshTime"] = json!(now);
    for (absolute, relative) in [
        ("expiresAt", "expiresIn"),
        ("refreshExpiresAt", "refreshExpiresIn"),
    ] {
        if auth[absolute].is_null() {
            if let Some(seconds) = auth[relative].as_i64() {
                auth[absolute] = json!(now.saturating_add(seconds.saturating_mul(1000)));
            }
        }
    }
    auth
}

pub async fn start() -> Result<WorkbuddyOAuthStartResponse, String> {
    let generation = {
        let mut login = LOGIN.lock().map_err(|error| error.to_string())?;
        login.generation += 1;
        login.generation
    };
    let client = client()?;
    let request = anonymous(
        client
            .post(format!("{ORIGIN}/v2/plugin/auth/state"))
            .query(&[("platform", "workbuddy-ai")])
            .header("X-Domain", HOST)
            .json(&json!({})),
    );
    let (status, body) = tokio::time::timeout(START_REQUEST_TIMEOUT, request_json(request))
        .await
        .map_err(|_| "WORKBUDDY_AI_NETWORK_TIMEOUT".to_string())??;
    let payload = data(status, &body)?;
    let state = payload["state"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or("WORKBUDDY_AI_MISSING_STATE")?;
    let mut url = Url::parse(
        payload["authUrl"]
            .as_str()
            .ok_or("WORKBUDDY_AI_MISSING_AUTH_URL")?,
    )
    .map_err(|error| error.to_string())?;
    if url.scheme() != "https" || url.host_str() != Some(HOST) {
        return Err("WORKBUDDY_AI_INVALID_AUTH_URL".into());
    }
    let id = uuid::Uuid::new_v4().to_string();
    url.query_pairs_mut().append_pair("loginSessionId", &id);
    let (cancel_tx, _) = watch::channel(false);
    let mut login = LOGIN.lock().map_err(|error| error.to_string())?;
    if login.generation != generation {
        return Err("WORKBUDDY_AI_LOGIN_CANCELLED".into());
    }
    if let Some(old) = login.pending.replace(PendingLogin {
        id: id.clone(),
        state: state.into(),
        client,
        deadline: Instant::now() + TIMEOUT,
        cancel_tx,
        polling: false,
    }) {
        let _ = old.cancel_tx.send(true);
    }
    Ok(WorkbuddyOAuthStartResponse {
        login_id: id,
        verification_uri: url.to_string(),
        verification_uri_complete: Some(url.to_string()),
        expires_in: TIMEOUT.as_secs(),
        interval_seconds: POLL_INTERVAL.as_secs(),
    })
}

pub fn cancel(id: Option<&str>) -> Result<(), String> {
    let mut login = LOGIN.lock().map_err(|error| error.to_string())?;
    if id.is_none() {
        login.generation += 1;
    }
    if login
        .pending
        .as_ref()
        .is_some_and(|pending| id.is_none_or(|id| id == pending.id))
    {
        if let Some(pending) = login.pending.take() {
            let _ = pending.cancel_tx.send(true);
        }
    }
    Ok(())
}

struct CompletionGuard<'a>(&'a str);
impl Drop for CompletionGuard<'_> {
    fn drop(&mut self) {
        let _ = cancel(Some(self.0));
    }
}

async fn poll(
    request: impl Fn() -> RequestBuilder,
    pending_code: i64,
    retry_account_auth: bool,
) -> Result<Value, String> {
    let mut retried = false;
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        let (status, body) = request_json(request()).await?;
        if body["code"].as_i64() == Some(pending_code) {
            continue;
        }
        if retry_account_auth && !retried && matches!(status.as_u16(), 401 | 403) {
            retried = true;
            continue;
        }
        return data(status, &body).cloned();
    }
}

async fn accounts(client: &Client, auth: &Value) -> Result<Vec<Value>, String> {
    let access_token = token(auth)?;
    let (status, body) = request_json(
        client
            .get(format!("{ORIGIN}/v2/plugin/accounts"))
            .header("X-Domain", domain(auth))
            .bearer_auth(access_token),
    )
    .await?;
    data(status, &body)?["accounts"]
        .as_array()
        .cloned()
        .ok_or_else(|| "WORKBUDDY_AI_MISSING_ACCOUNTS".into())
}

fn same_account(left: &Value, right: &Value) -> bool {
    uid(left).is_some()
        && uid(left) == uid(right)
        && left["enterpriseId"].as_str().filter(|v| !v.is_empty())
            == right["enterpriseId"].as_str().filter(|v| !v.is_empty())
}

fn build_session(auth: Value, selected: Value, all_accounts: Vec<Value>) -> Result<Value, String> {
    if uid(&selected).is_none() {
        return Err("WORKBUDDY_AI_MISSING_ACCOUNT_ID".into());
    }
    let mut account = selected;
    let mut snapshot = all_accounts;
    if let Some(previous) = snapshot.iter().find(|item| same_account(item, &account)) {
        if let (Some(current), Some(details)) = (account.as_object_mut(), previous.as_object()) {
            for (key, value) in details {
                current.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
    } else {
        snapshot.push(account.clone());
    }
    let available: Vec<_> = snapshot
        .iter()
        .filter(|item| item["pluginEnabled"].as_bool() == Some(true))
        .cloned()
        .collect();
    Ok(json!({
        "auth": auth,
        "account": account,
        "accounts": available,
        "allAccounts": snapshot,
    }))
}

async fn login(client: &Client, state: &str) -> Result<Value, String> {
    let auth = normalize_auth(
        poll(
            || {
                anonymous(
                    client
                        .get(format!("{ORIGIN}/v2/plugin/auth/token"))
                        .query(&[("state", state)]),
                )
            },
            11217,
            false,
        )
        .await?,
    );
    let access_token = token(&auth)?;
    let selected = poll(
        || {
            client
                .get(format!("{ORIGIN}/v2/plugin/login/account"))
                .query(&[("state", state)])
                .bearer_auth(access_token)
                .header("X-Domain", domain(&auth))
                .header("X-No-User-Id", "true")
                .header("X-No-Enterprise-Id", "true")
                .header("X-No-Department-Info", "true")
        },
        12151,
        true,
    )
    .await?;
    let snapshot = accounts(client, &auth).await?;
    build_session(auth, selected, snapshot)
}

pub async fn complete(id: &str) -> Result<Value, String> {
    let (state, client, deadline, mut cancel_rx) = {
        let mut login_state = LOGIN.lock().map_err(|error| error.to_string())?;
        let pending = login_state
            .pending
            .as_mut()
            .filter(|login| login.id == id)
            .ok_or("WORKBUDDY_AI_LOGIN_CANCELLED")?;
        if pending.polling {
            return Err("WORKBUDDY_AI_LOGIN_IN_PROGRESS".into());
        }
        pending.polling = true;
        (
            pending.state.clone(),
            pending.client.clone(),
            pending.deadline,
            pending.cancel_tx.subscribe(),
        )
    };
    let _guard = CompletionGuard(id);
    let cancelled = async {
        while !*cancel_rx.borrow() {
            if cancel_rx.changed().await.is_err() {
                break;
            }
        }
    };
    tokio::select! {
        biased;
        _ = cancelled => Err("WORKBUDDY_AI_LOGIN_CANCELLED".into()),
        result = tokio::time::timeout_at(deadline, login(&client, &state)) => {
            result.map_err(|_| "WORKBUDDY_AI_LOGIN_TIMEOUT".to_string())?
        }
    }
}

pub async fn session_from_access_token(access_token: &str) -> Result<Value, String> {
    let client = client()?;
    let auth = json!({ "accessToken": access_token, "domain": HOST });
    let snapshot = accounts(&client, &auth).await?;
    let selected = snapshot
        .iter()
        .find(|item| item["lastLogin"].as_bool() == Some(true))
        .or_else(|| snapshot.first())
        .cloned()
        .ok_or("WORKBUDDY_AI_MISSING_ACCOUNTS")?;
    build_session(auth, selected, snapshot)
}

pub async fn renew_auth(session_value: &Value) -> Result<Value, String> {
    let client = client()?;
    let mut auth = session_value["auth"].clone();
    if let Some(refresh_token) = auth["refreshToken"]
        .as_str()
        .filter(|value| !value.is_empty())
    {
        let access_token = token(&auth)?;
        let (status, body) = request_json(
            client
                .post(format!("{ORIGIN}/v2/plugin/auth/token/refresh"))
                .bearer_auth(access_token)
                .header("X-Domain", domain(&auth))
                .header("X-Refresh-Token", refresh_token)
                .header("X-Auth-Refresh-Source", "plugin")
                .json(&json!({})),
        )
        .await?;
        let mut renewed = normalize_auth(data(status, &body)?.clone());
        token(&renewed)?;
        if renewed["refreshToken"].is_null() {
            renewed["refreshToken"] = auth["refreshToken"].clone();
        }
        if renewed["domain"].is_null() {
            renewed["domain"] = auth["domain"].clone();
        }
        auth = renewed;
    }
    let mut renewed = session_value.clone();
    renewed["auth"] = auth;
    Ok(renewed)
}

fn insert_header(headers: &mut HeaderMap, name: &'static str, value: String) -> Result<(), String> {
    let value = HeaderValue::from_str(&value)
        .map_err(|error| format!("WorkBuddy AI 请求头 {name} 无效: {error}"))?;
    headers.insert(name, value);
    Ok(())
}

fn billing_headers(session: &Value) -> Result<HeaderMap, String> {
    let auth = &session["auth"];
    let account = &session["account"];
    let access_token = token(auth)?;
    let mut headers = HeaderMap::new();
    insert_header(&mut headers, "Authorization", format!("Bearer {access_token}"))?;
    insert_header(&mut headers, "Accept", "application/json".into())?;
    insert_header(&mut headers, "Content-Type", "application/json".into())?;
    insert_header(&mut headers, "User-Agent", CHECKIN_USER_AGENT.into())?;
    insert_header(&mut headers, "X-Domain", domain(auth).to_string())?;
    insert_header(&mut headers, "X-Product", "SaaS".into())?;
    insert_header(&mut headers, "X-IDE-Type", "WorkBuddy".into())?;
    insert_header(&mut headers, "Accept-Language", "en".into())?;
    if let Some(id) = uid(account) {
        insert_header(&mut headers, "X-User-Id", id.to_string())?;
    }
    if let Some(enterprise_id) = account["enterpriseId"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        insert_header(&mut headers, "X-Enterprise-Id", enterprise_id.to_string())?;
        insert_header(&mut headers, "X-Tenant-Id", enterprise_id.to_string())?;
    }
    Ok(headers)
}

pub async fn credit_usage(session: &Value) -> Result<Value, String> {
    let headers = billing_headers(session)?;
    let client = client_with_connect_timeout(Duration::from_secs(6))?;
    if session["account"]["enterpriseId"]
        .as_str()
        .is_some_and(|id| !id.is_empty())
    {
        let (status, body) = request_json(
            client
                .post(format!("{ORIGIN}/v2/billing/meter/get-enterprise-user-usage"))
                .headers(headers)
                .json(&json!({})),
        )
        .await?;
        data(status, &body)?;
        return super::workbuddy_oauth::wrap_enterprise_usage_as_resource(&body);
    }
    super::buddy_resource_api::fetch_international(&client, ORIGIN, headers).await
}

fn checkin_client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(CHECKIN_CONNECT_TIMEOUT)
        .timeout(CHECKIN_REQUEST_TIMEOUT)
        .user_agent(CHECKIN_USER_AGENT)
        .build()
        .map_err(|error| format!("创建 WorkBuddy AI 签到 HTTP 客户端失败: {error}"))
}

const CHECKIN_CLAIM_RETRY_DELAYS: [u64; 2] = [2, 4];

fn inactive_checkin_status() -> CheckinStatusResponse {
    CheckinStatusResponse {
        today_checked_in: false,
        active: false,
        streak_days: 0,
        daily_credit: 0,
        today_credit: None,
        next_streak_day: None,
        is_streak_day: None,
        checkin_dates: None,
        streak_bonus_days: None,
        streak_bonus_credit: None,
    }
}

fn checked_in_checkin_status() -> CheckinStatusResponse {
    CheckinStatusResponse {
        today_checked_in: true,
        active: true,
        streak_days: 0,
        daily_credit: 0,
        today_credit: None,
        next_streak_day: None,
        is_streak_day: None,
        checkin_dates: None,
        streak_bonus_days: None,
        streak_bonus_credit: None,
    }
}

fn parse_checkin_code(body: &Value) -> i64 {
    body.get("code")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(-1)
}

fn is_already_checked_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    message.contains("已签到")
        || message.contains("已领取")
        || lower.contains("already check")
        || lower.contains("already claim")
}

fn is_transient_checkin_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504)
}

fn parse_checkin_status_payload(body: &Value) -> Result<CheckinStatusResponse, String> {
    let payload = body.get("data").unwrap_or(&Value::Null);
    if payload.is_null() {
        return Ok(inactive_checkin_status());
    }
    super::codebuddy_cn_oauth::parse_checkin_status_data(payload)
        .map_err(|error| format!("解析 WorkBuddy AI 签到状态失败: {error}"))
}

pub async fn get_checkin_status(session: &Value) -> Result<CheckinStatusResponse, String> {
    let client = checkin_client()?;
    let headers = billing_headers(session)?;
    let (status, body) = request_json(
        client
            .post(format!("{ORIGIN}/v2/billing/meter/checkin-activity-status"))
            .headers(headers)
            .json(&json!({})),
    )
    .await?;
    let code = parse_checkin_code(&body);
    if code == 1001 {
        return Ok(checked_in_checkin_status());
    }
    if !status.is_success() || (code != 0 && code != 200) {
        let message = body
            .get("msg")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Check-in status query failed");
        if is_already_checked_message(message) {
            return Ok(checked_in_checkin_status());
        }
        return Err(format!("WorkBuddy AI 签到状态查询失败: {message}"));
    }
    parse_checkin_status_payload(&body)
}

pub async fn perform_checkin(session: &Value) -> Result<CheckinResponse, String> {
    let client = checkin_client()?;
    let status_snapshot = get_checkin_status(session).await?;
    if !status_snapshot.active {
        return Ok(CheckinResponse {
            success: false,
            message: Some("签到活动未开启或不适用".to_string()),
            reward: None,
            credit: None,
            streak_days: None,
            is_streak_day: None,
            next_checkin_in: None,
        });
    }
    if status_snapshot.today_checked_in {
        return Ok(CheckinResponse {
            success: false,
            message: Some("今日已签到".to_string()),
            reward: None,
            credit: status_snapshot.today_credit,
            streak_days: Some(status_snapshot.streak_days),
            is_streak_day: status_snapshot.is_streak_day,
            next_checkin_in: None,
        });
    }

    let headers = billing_headers(session)?;
    let mut last_error: Option<String> = None;
    for attempt in 0..=CHECKIN_CLAIM_RETRY_DELAYS.len() {
        let result = request_json(
            client
                .post(format!("{ORIGIN}/v2/billing/meter/daily-checkin"))
                .headers(headers.clone())
                .json(&json!({})),
        )
        .await;
        match result {
            Ok((status, body)) => {
                let code = parse_checkin_code(&body);
                if status.is_success() && (code == 0 || code == 200) {
                    let payload = body.get("data").cloned().unwrap_or(Value::Null);
                    let credit = payload
                        .get("credit")
                        .or_else(|| payload.get("credits"))
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
                    let streak_days = payload
                        .get("streak_days")
                        .or_else(|| payload.get("streakDays"))
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
                    let is_streak_day = payload
                        .get("is_streak_day")
                        .or_else(|| payload.get("isStreakDay"))
                        .and_then(Value::as_bool);
                    let next_checkin_in = payload
                        .get("next_checkin_in")
                        .or_else(|| payload.get("nextCheckinIn"))
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
                    return Ok(CheckinResponse {
                        success: true,
                        message: body.get("msg").and_then(Value::as_str).map(str::to_string),
                        reward: if payload.is_null() {
                            None
                        } else {
                            Some(payload)
                        },
                        credit,
                        streak_days,
                        is_streak_day,
                        next_checkin_in,
                    });
                }
                let message = body
                    .get("msg")
                    .or_else(|| body.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Check-in failed")
                    .to_string();
                if code == 1001 || is_already_checked_message(&message) {
                    return Ok(CheckinResponse {
                        success: false,
                        message: Some(message),
                        reward: None,
                        credit: None,
                        streak_days: None,
                        is_streak_day: None,
                        next_checkin_in: None,
                    });
                }
                if is_transient_checkin_status(status)
                    && attempt < CHECKIN_CLAIM_RETRY_DELAYS.len()
                {
                    tokio::time::sleep(Duration::from_secs(CHECKIN_CLAIM_RETRY_DELAYS[attempt]))
                        .await;
                    last_error = Some(message);
                    continue;
                }
                return Ok(CheckinResponse {
                    success: false,
                    message: Some(message),
                    reward: None,
                    credit: None,
                    streak_days: None,
                    is_streak_day: None,
                    next_checkin_in: None,
                });
            }
            Err(error) => {
                if attempt < CHECKIN_CLAIM_RETRY_DELAYS.len() {
                    tokio::time::sleep(Duration::from_secs(CHECKIN_CLAIM_RETRY_DELAYS[attempt]))
                        .await;
                    last_error = Some(error);
                    continue;
                }
                return Err(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| "WorkBuddy AI 签到失败".to_string()))
}
