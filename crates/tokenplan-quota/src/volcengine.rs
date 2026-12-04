//! Volcengine Ark control-plane access for Coding Plan quota — the
//! Volcengine V4 (HMAC-SHA256) request signature plus the
//! `open.volcengineapi.com` Ark client for `GetCodingPlanUsage`.
//!
//! Wire facts: the Coding Plan's inference key (data plane,
//! `ark.<region>.volces.com/api/coding/v3`) cannot read quota; the usage
//! query is a control-plane OpenAPI action that only accepts the
//! **account Access Key pair** (AccessKeyID + SecretAccessKey) — the same
//! "only account-level credentials read quota" family as Tencent Hy
//! (official Base URL and authentication policy). The signature follows
//! Volcengine's own SDK (`volc-sdk-golang base/sign.go GetSignRequest`):
//! HMAC-SHA256 over the canonical request with the signed headers sorted
//! (`content-type;host;x-content-sha256;x-date`), the scope
//! `date/region/ark/request`, and a key chain derived from the bare
//! Secret. `volc_authorization_matches_the_sdk` pins signatures the SDK
//! made (captured 2026-10-09T08:30:15Z).

use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::QuotaError;
use crate::tencent::civil_from_days;
use crate::transport::{HttpRequest, HttpResponse, HttpTransport, Method};

pub const VOLC_OPENAPI_HOST: &str = "open.volcengineapi.com";
pub const VOLC_API_VERSION: &str = "2024-01-01";
/// CLAT's Coding Plan presets pin `ark.cn-beijing.volces.com`.
pub const DEFAULT_REGION: &str = "cn-beijing";
const SERVICE: &str = "ark";
const CONTENT_TYPE: &str = "application/json";
const SIGNED_HEADERS: &str = "content-type;host;x-content-sha256;x-date";

type HmacSha256 = Hmac<Sha256>;

/// Volcengine account Access Key pair — never the Coding Plan API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolcCredential {
    pub access_key_id: String,
    pub secret_access_key: String,
}

fn hmac_bytes(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// UTC `YYYYMMDDThhmmssZ` for the epoch second (the `X-Date` header).
fn utc_datetime(timestamp_secs: u64) -> String {
    let (year, month, day) = civil_from_days(timestamp_secs / 86_400);
    let (hour, minute, second) = (
        (timestamp_secs % 86_400) / 3_600,
        (timestamp_secs % 3_600) / 60,
        timestamp_secs % 60,
    );
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

/// One Coding Plan usage window as the provider reports it: the share
/// **used** (0..100) and the reset instant (epoch **seconds**, as sent).
#[derive(Debug, Clone, PartialEq)]
pub struct VolcUsageWindow {
    pub window_hours: u64,
    pub used_percent: f64,
    pub reset_at_ms: Option<u64>,
}

/// `Level` → window hours (`session` is the rolling 5-hour window).
/// Unknown levels stay out — no invented windows.
fn level_window_hours(level: &str) -> Option<u64> {
    match level {
        "session" => Some(5),
        "weekly" => Some(168),
        "monthly" => Some(720),
        _ => None,
    }
}

/// The V4 `Authorization` header (plus `X-Date` and `X-Content-Sha256`
/// values) for a POST to the control plane's `/` with `query` and `body`.
pub fn volc_authorization(
    credential: &VolcCredential,
    region: &str,
    timestamp_secs: u64,
    action: &str,
    payload: &[u8],
) -> (String, String, String) {
    let x_date = utc_datetime(timestamp_secs);
    let date = &x_date[..8];
    let content_sha = sha256_hex(payload);
    // Action < Version sorts first; both are already percent-safe.
    let query = format!("Action={action}&Version={VOLC_API_VERSION}");
    let canonical_request = format!(
        "POST\n/\n{query}\ncontent-type:{CONTENT_TYPE}\nhost:{VOLC_OPENAPI_HOST}\nx-content-sha256:{content_sha}\nx-date:{x_date}\n\n{SIGNED_HEADERS}\n{content_sha}"
    );
    let scope = format!("{date}/{region}/{SERVICE}/request");
    let string_to_sign = format!(
        "HMAC-SHA256\n{x_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes()),
    );
    let mut key = hmac_bytes(credential.secret_access_key.as_bytes(), date.as_bytes());
    for part in [region, SERVICE, "request"] {
        key = hmac_bytes(&key, part.as_bytes());
    }
    let signature = hex(&hmac_bytes(&key, string_to_sign.as_bytes()));
    (
        format!(
            "HMAC-SHA256 Credential={}/{scope}, SignedHeaders={SIGNED_HEADERS}, Signature={signature}",
            credential.access_key_id,
        ),
        x_date,
        content_sha,
    )
}

pub struct VolcArkClient<'a> {
    transport: &'a dyn HttpTransport,
    credential: VolcCredential,
    region: String,
    /// Overrideable clock for tests (epoch seconds).
    now: Option<u64>,
}

impl<'a> VolcArkClient<'a> {
    pub fn new(transport: &'a dyn HttpTransport, credential: VolcCredential) -> Self {
        Self {
            transport,
            credential,
            region: DEFAULT_REGION.into(),
            now: None,
        }
    }

    /// `GetCodingPlanUsage` — the Coding Plan's 5-hour/weekly/monthly
    /// usage windows.
    pub fn coding_plan_usage(&self) -> Result<Vec<VolcUsageWindow>, QuotaError> {
        let response = self.call("GetCodingPlanUsage")?;
        parse_coding_plan_usage(&response)
    }

    fn call(&self, action: &str) -> Result<Value, QuotaError> {
        let timestamp = self.now.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs())
                .unwrap_or_default()
        });
        let payload = "{}";
        let (authorization, x_date, content_sha) = volc_authorization(
            &self.credential,
            &self.region,
            timestamp,
            action,
            payload.as_bytes(),
        );
        let response: HttpResponse = self.transport.send(HttpRequest {
            method: Method::Post,
            url: format!("https://{VOLC_OPENAPI_HOST}/?Action={action}&Version={VOLC_API_VERSION}"),
            headers: vec![
                ("Content-Type".into(), CONTENT_TYPE.into()),
                ("Host".into(), VOLC_OPENAPI_HOST.into()),
                ("Authorization".into(), authorization),
                ("X-Date".into(), x_date),
                ("X-Content-Sha256".into(), content_sha),
            ],
            body: Some(payload.to_string()),
        })?;
        if response.status >= 400 {
            return Err(QuotaError::Http(response.status, response.body));
        }
        let raw: Value = serde_json::from_str(&response.body)
            .map_err(|error| QuotaError::shape(format!("volcengine response: {error}")))?;
        if let Some(error) = raw
            .get("ResponseMetadata")
            .and_then(|meta| meta.get("Error"))
        {
            let code = error
                .get("Code")
                .and_then(Value::as_str)
                .unwrap_or("VolcengineError");
            let message = error
                .get("Message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            return Err(QuotaError::envelope(code, message));
        }
        raw.get("Result")
            .cloned()
            .ok_or_else(|| QuotaError::shape("volcengine response has no Result envelope"))
    }
}

/// `Result.QuotaUsage[]`: `Level` session/weekly/monthly, `Percent` is the
/// share used (number or numeric string), `ResetTimestamp` is epoch
/// seconds. Unknown levels are dropped, missing resets stay absent.
pub fn parse_coding_plan_usage(result: &Value) -> Result<Vec<VolcUsageWindow>, QuotaError> {
    let rows = result
        .get("QuotaUsage")
        .and_then(Value::as_array)
        .ok_or_else(|| QuotaError::shape("coding plan usage has no QuotaUsage rows"))?;
    let mut windows = Vec::new();
    for row in rows {
        let Some(window_hours) = row
            .get("Level")
            .and_then(Value::as_str)
            .and_then(level_window_hours)
        else {
            continue;
        };
        let Some(used_percent) = numeric(row.get("Percent")) else {
            continue;
        };
        let reset_at_ms = row
            .get("ResetTimestamp")
            .and_then(|value| numeric(Some(value)))
            .filter(|seconds| *seconds > 0.0 && seconds.fract() == 0.0)
            .map(|seconds| seconds as u64 * 1000);
        windows.push(VolcUsageWindow {
            window_hours,
            used_percent,
            reset_at_ms,
        });
    }
    if windows.is_empty() {
        return Err(QuotaError::shape(
            "coding plan usage carries no known window",
        ));
    }
    Ok(windows)
}

fn numeric(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::HttpResponse;
    use std::sync::Mutex;

    struct Scripted {
        response: HttpResponse,
        sent: Mutex<Option<HttpRequest>>,
    }
    impl HttpTransport for Scripted {
        fn send(&self, request: HttpRequest) -> Result<HttpResponse, QuotaError> {
            *self.sent.lock().unwrap() = Some(request);
            Ok(self.response.clone())
        }
    }

    /// SDK-generated signatures (volc-sdk-golang base.GetSignRequest, see
    /// module docs): any deviation in the canonical request, scope or key
    /// chain breaks them.
    #[test]
    fn volc_authorization_matches_the_sdk() {
        let credential = VolcCredential {
            access_key_id: "AKLTexample".into(),
            secret_access_key: "c2VjcmV0LWV4YW1wbGU=".into(),
        };
        let instant = 1_791_534_615; // 2026-10-09T08:30:15Z
        for (region, action, signature) in [
            (
                "cn-beijing",
                "GetCodingPlanUsage",
                "deb80c0cd8bd77768ca40f6d47c7204621c0994428f6ab77e23b76e15dc4c047",
            ),
            (
                "cn-shanghai",
                "GetAFPUsage",
                "8a241be0996c93de4dfcd9e8b1db37494bf63170804fcaebe8380ff7dca2bb23",
            ),
        ] {
            let (auth, x_date, content_sha) =
                volc_authorization(&credential, region, instant, action, b"{}");
            assert_eq!(
                auth,
                format!(
                    "HMAC-SHA256 Credential=AKLTexample/20261009/{region}/ark/request, \
                     SignedHeaders=content-type;host;x-content-sha256;x-date, Signature={signature}"
                ),
                "{action}"
            );
            assert_eq!(x_date, "20261009T083015Z");
            // sha256("{}")
            assert_eq!(
                content_sha,
                "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
            );
        }
        // Any input change must move the signature.
        let (base, ..) = volc_authorization(
            &credential,
            "cn-beijing",
            instant,
            "GetCodingPlanUsage",
            b"{}",
        );
        let (moved, ..) = volc_authorization(
            &credential,
            "cn-beijing",
            instant + 1,
            "GetCodingPlanUsage",
            b"{}",
        );
        assert_ne!(base, moved);
    }

    #[test]
    fn utc_datetime_formats_compact_utc() {
        assert_eq!(utc_datetime(0), "19700101T000000Z");
        assert_eq!(utc_datetime(1_791_534_615), "20261009T083015Z");
        // Day rollover and leap day.
        assert_eq!(utc_datetime(86_399), "19700101T235959Z");
        assert_eq!(utc_datetime(951_782_400), "20000229T000000Z");
    }

    /// The pi-ark-usage fixture shape: used percent (number and numeric
    /// string), reset seconds → ms, unknown level dropped.
    #[test]
    fn coding_plan_usage_maps_windows() {
        let body = r#"{"Result":{"Status":"ok","UpdateTimestamp":1758000000,"QuotaUsage":[
            {"Level":"session","Percent":10.5,"ResetTimestamp":1758100000},
            {"Level":"weekly","Percent":20.25,"ResetTimestamp":1758200000},
            {"Level":"monthly","Percent":"30.75","ResetTimestamp":1758300000},
            {"Level":"daily","Percent":1}]},"ResponseMetadata":{}}"#;
        let transport = Scripted {
            response: HttpResponse {
                status: 200,
                body: body.into(),
            },
            sent: Mutex::new(None),
        };
        let client = VolcArkClient {
            transport: &transport,
            credential: VolcCredential {
                access_key_id: "id".into(),
                secret_access_key: "key".into(),
            },
            region: DEFAULT_REGION.into(),
            now: Some(1_764_000_000),
        };
        let windows = client.coding_plan_usage().unwrap();
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].window_hours, 5);
        assert_eq!(windows[0].used_percent, 10.5);
        assert_eq!(windows[0].reset_at_ms, Some(1_758_100_000_000));
        assert_eq!(windows[1].window_hours, 168);
        assert_eq!(windows[2].used_percent, 30.75);
        assert_eq!(windows[2].reset_at_ms, Some(1_758_300_000_000));

        let sent = transport
            .sent
            .lock()
            .unwrap()
            .take()
            .expect("request captured");
        assert_eq!(
            sent.url,
            "https://open.volcengineapi.com/?Action=GetCodingPlanUsage&Version=2024-01-01"
        );
        let header = |name: &str| {
            sent.headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
                .unwrap()
                .to_owned()
        };
        assert_eq!(header("Content-Type"), CONTENT_TYPE);
        assert_eq!(header("X-Date"), "20251124T160000Z");
        assert!(header("Authorization").starts_with("HMAC-SHA256 Credential=id/"));
        assert_eq!(sent.body.as_deref(), Some("{}"));
    }

    #[test]
    fn error_envelopes_surface_and_empty_usage_fails_closed() {
        let transport = Scripted {
            response: HttpResponse {
                status: 200,
                body: r#"{"ResponseMetadata":{"Error":{"Code":"AccessDenied","Message":"no ark access"}}}"#.into(),
            },
            sent: Mutex::new(None),
        };
        let client = VolcArkClient::new(
            &transport,
            VolcCredential {
                access_key_id: "id".into(),
                secret_access_key: "key".into(),
            },
        );
        assert_eq!(
            client.coding_plan_usage().unwrap_err(),
            QuotaError::envelope("AccessDenied", "no ark access")
        );
        assert!(parse_coding_plan_usage(&serde_json::json!({"QuotaUsage":[]})).is_err());
        assert!(parse_coding_plan_usage(&serde_json::json!({})).is_err());
        // A missing reset stays absent; zero reset stays absent.
        let windows = parse_coding_plan_usage(&serde_json::json!({"QuotaUsage":[
            {"Level":"session","Percent":0,"ResetTimestamp":0}]}))
        .unwrap();
        assert_eq!(windows[0].used_percent, 0.0);
        assert_eq!(windows[0].reset_at_ms, None);
    }
}
