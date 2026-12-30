//! WorkBuddy 5.9+ resource API (zero-Tauri, shared by WorkBuddy AI).
//! Bounded pages/bytes and deadline; failures never return partial balances.
use reqwest::{header::HeaderMap, Client};
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};

const PAGE_SIZE: usize = 200;
const MAX_PAGES: usize = 10;
const RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const GROUP_BYTES: usize = 4 * 1024 * 1024;
const PAID: &[&str] = &[
    "TCACA_code_002_AkiJS3ZHF5",
    "TCACA_code_005_maRGyrHhw1",
    "TCACA_code_003_FAnt7lcmRT",
    "TCACA_code_023_4xbGhMrE6q",
    "TCACA_code_026_BaESVICNoi",
    "TCACA_code_027_0FCGVA6vSa",
    "TCACA_code_043_6oIkxT7Z0S",
    "TCACA_code_009_0XmEQc2xOf",
    "TCACA_code_038_OhvqZtiPKr",
    "TCACA_code_036_lupO5WgNdG",
];
const FREE: &[&str] = &[
    "TCACA_code_001_PqouKr6QWV",
    "TCACA_code_008_cfWoLwvjU4",
    "TCACA_code_035_ArVxJcGDsm",
    "TCACA_code_006_DbXS0lrypC",
    "TCACA_code_039_KRcQj7wUat",
    "TCACA_code_040_mi9rCYg46x",
    "TCACA_code_007_nzdH5h4Nl0",
    "TCACA_code_028_NtpWi0jzXs",
    "TCACA_code_037_WxOD3MpI2o",
    "TCACA_code_029_6wCGEWquYy",
    "TCACA_code_030_BjSt89qTvr",
];

async fn post(
    client: &Client,
    base: &str,
    route: &str,
    headers: &HeaderMap,
    body: &Value,
) -> Result<(Value, usize), String> {
    let mut response = client
        .post(format!(
            "{}/billing/meter/{}",
            base.trim_end_matches('/'),
            route
        ))
        .headers(headers.clone())
        .json(body)
        .send()
        .await
        .map_err(|e| format!("BUDDY_RESOURCE_NETWORK: {}", e))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "BUDDY_RESOURCE_HTTP: {} {}",
            route,
            status.as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > RESPONSE_BYTES {
            return Err("BUDDY_RESOURCE_RESPONSE_LIMIT".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("BUDDY_RESOURCE_JSON: {}", e))?;
    if let Some(code) = value.get("code").and_then(Value::as_i64) {
        if code != 0 && code != 200 {
            return Err(format!("BUDDY_RESOURCE_API: {} {}", route, code));
        }
    }
    let data = value
        .get("data")
        .filter(|v| v.is_object())
        .ok_or("BUDDY_RESOURCE_DATA_MISSING")?;
    Ok((data.clone(), bytes.len()))
}

async fn post_usage(
    client: &Client,
    base: &str,
    route: &str,
    headers: &HeaderMap,
    body: &Value,
    retry: bool,
) -> Result<(Value, usize), String> {
    let result = post(client, base, route, headers, body).await;
    if retry
        && result.as_ref().err().is_some_and(|error| {
            error.starts_with("BUDDY_RESOURCE_NETWORK:")
                || ["408", "429", "500", "502", "503", "504"]
                    .iter()
                    .any(|status| {
                        error
                            .strip_prefix("BUDDY_RESOURCE_HTTP: ")
                            .and_then(|value| value.rsplit_once(' '))
                            .is_some_and(|(_, code)| code == *status)
                    })
        })
    {
        tokio::time::sleep(Duration::from_secs(1)).await;
        return post(client, base, route, headers, body).await;
    }
    result
}

fn page_body(paid: bool, page: usize, date: &str) -> Value {
    let mut body = json!({
        "PageNumber": page,
        "PageSize": PAGE_SIZE,
        "PackageCodes": if paid { PAID } else { FREE },
        "Status": [0, 3],
    });
    if paid {
        body["NeedRenewInfo"] = json!(true);
    } else {
        body["SlicePeriodStartTime"] = json!(format!("{} 00:00:00", date));
        body["SlicePeriodEndTime"] = json!(format!("{} 23:59:59", date));
    }
    body
}

fn package_page(data: &Value) -> Result<(&[Value], Option<u64>), String> {
    let accounts = match data.get("Accounts") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(items)) => items.as_slice(),
        _ => return Err("BUDDY_RESOURCE_ACCOUNTS_INVALID".into()),
    };
    let total = data
        .get("TotalCount")
        .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
        .filter(|count| *count > 0);
    Ok((accounts, total))
}

fn append_page(
    items: &mut Vec<Value>,
    total: &mut Option<u64>,
    page: &Value,
) -> Result<bool, String> {
    let (accounts, page_total) = package_page(page)?;
    *total = page_total.or(*total);
    if accounts.len() > PAGE_SIZE
        || total.is_some_and(|count| count > (PAGE_SIZE * MAX_PAGES) as u64)
    {
        return Err("BUDDY_RESOURCE_PAGE_LIMIT".into());
    }
    items.extend(accounts.iter().cloned());
    match *total {
        Some(count) if items.len() as u64 >= count => Ok(true),
        Some(_) if accounts.is_empty() => Err("BUDDY_RESOURCE_INCOMPLETE".into()),
        Some(_) => Ok(false),
        None => Ok(accounts.len() < PAGE_SIZE),
    }
}

async fn group(
    client: &Client,
    base: &str,
    headers: &HeaderMap,
    paid: bool,
    date: &str,
    retry: bool,
) -> Result<Vec<Value>, String> {
    let route = if paid {
        "get-user-resource-paid-packages"
    } else {
        "get-user-resource-free-packages"
    };
    let mut items = Vec::new();
    let mut total = None;
    let mut bytes = 0;
    for page in 1..=MAX_PAGES {
        let (data, size) = post_usage(
            client,
            base,
            route,
            headers,
            &page_body(paid, page, date),
            retry,
        )
        .await?;
        bytes += size;
        if bytes > GROUP_BYTES {
            return Err("BUDDY_RESOURCE_GROUP_LIMIT".into());
        }
        if append_page(&mut items, &mut total, &data)? {
            return Ok(items);
        }
        tokio::task::yield_now().await;
    }
    Err("BUDDY_RESOURCE_INCOMPLETE".into())
}

fn merge(summary: Value, paid: Vec<Value>, free: Vec<Value>) -> Value {
    let mut seen = HashSet::new();
    let resources: Vec<_> = paid
        .into_iter()
        .chain(free)
        .filter(|item| {
            let id = item.get("ResourceId").and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            });
            match id.filter(|id| !id.is_empty()) {
                Some(id) => seen.insert(id),
                None => true,
            }
        })
        .collect();
    json!({"code": 0, "data": {"resources": resources, "resourceSummary": summary}})
}

pub(crate) async fn fetch_international(
    client: &Client,
    base: &str,
    headers: HeaderMap,
) -> Result<Value, String> {
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    tokio::time::timeout(Duration::from_secs(30), async {
        let summary_request = json!({});
        let ((summary, _), paid, free) = tokio::try_join!(
            post_usage(
                client,
                base,
                "get-user-resource-summary",
                &headers,
                &summary_request,
                true,
            ),
            group(client, base, &headers, true, &date, true),
            group(client, base, &headers, false, &date, true),
        )?;
        if !summary["Packages"].is_array() {
            return Err("BUDDY_RESOURCE_SUMMARY_MISSING".into());
        }
        Ok(merge(summary, paid, free))
    })
    .await
    .map_err(|_| "BUDDY_RESOURCE_TIMEOUT".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_deduplicates_by_resource_id_and_preserves_anonymous() {
        let merged = merge(
            json!({ "Packages": [] }),
            vec![
                json!({ "ResourceId": "r1", "Amount": 1 }),
                json!({ "Amount": 2 }),
            ],
            vec![
                json!({ "ResourceId": "r1", "Amount": 3 }),
                json!({ "ResourceId": "r2", "Amount": 4 }),
                json!({ "Amount": 5 }),
            ],
        );
        let resources = merged["data"]["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 4);
    }
}
