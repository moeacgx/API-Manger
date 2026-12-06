use crate::{fetch::public_address, upstream_admin::is_native_pat};
use api_manger_access::{Secret, credentials::Verdict};
use serde::Deserialize;
use std::{borrow::Cow, future::Future, net::SocketAddr, time::Duration};
use url::{Host, Url};
use zeroize::Zeroizing;

const MAX_RESPONSE: usize = 128 * 1024;

fn classify_pat(body: &[u8], token_id: i64, user_id: i64) -> Verdict {
    #[derive(Deserialize)]
    struct ProofResponse {
        success: bool,
        data: Option<ProofData>,
    }
    #[derive(Deserialize)]
    struct ProofData {
        id: i64,
        user_id: i64,
    }
    let Ok(proof) = serde_json::from_slice::<ProofResponse>(body) else {
        return Verdict::Unproven;
    };
    if !proof.success {
        return Verdict::Rejected;
    }
    let Some(data) = proof.data else {
        return Verdict::Unproven;
    };
    if data.id <= 0 || data.user_id <= 0 {
        return Verdict::Rejected;
    }
    if data.id == token_id && data.user_id == user_id {
        Verdict::Approved
    } else {
        Verdict::Rejected
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verification {
    VerificationRequired,
    Rejected,
    Unverified,
    Unavailable,
}

pub fn normalize_base(raw: &str) -> Option<Url> {
    if raw.len() > 300
        || raw.bytes().any(|byte| {
            byte.is_ascii_control() || byte.is_ascii_whitespace() || b"\\%?#".contains(&byte)
        })
    {
        return None;
    }
    let (scheme, remainder) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let (authority, path) = remainder.split_once('/').unwrap_or((remainder, ""));
    if authority.is_empty() || authority.contains('@') || path.ends_with("//") {
        return None;
    }
    let segments = path.strip_suffix('/').unwrap_or(path);
    if !segments.is_empty()
        && segments.split('/').any(|segment| {
            segment.is_empty()
                || matches!(segment, "." | "..")
                || !segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
        })
        || path.starts_with('/')
    {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    let Host::Domain(host) = url.host()? else {
        return None;
    };
    if url.port_or_known_default() != Some(443)
        || host.len() > 253
        || !host.contains('.')
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        || [
            ".localhost",
            ".local",
            ".internal",
            ".invalid",
            ".test",
            ".example",
            ".onion",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
    {
        return None;
    }
    if !segments.is_empty() {
        url.set_path(&format!("/{segments}"));
    }
    (url.as_str().len() <= 300).then_some(url)
}

pub(crate) async fn resolve_public(host: &str) -> Option<Vec<SocketAddr>> {
    let mut addresses = Vec::new();
    for address in tokio::net::lookup_host((host, 443)).await.ok()? {
        if addresses.len() == 16 || !public_address(address.ip()) {
            return None;
        }
        addresses.push(address);
    }
    (!addresses.is_empty()).then_some(addresses)
}

pub(crate) fn pinned_https(
    url: &Url,
    addresses: &[SocketAddr],
    timeout: Duration,
) -> Option<reqwest::Client> {
    if addresses.is_empty()
        || addresses.len() > 16
        || addresses
            .iter()
            .any(|address| address.port() != 443 || !public_address(address.ip()))
    {
        return None;
    }
    reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(3))
        .timeout(timeout)
        .pool_max_idle_per_host(0)
        .referer(false)
        .resolve_to_addrs(url.host_str()?, addresses)
        .build()
        .ok()
}

#[derive(Clone, Copy)]
pub enum Protocol {
    Sub2apiLogin,
    Models,
    NewApiPat { user_id: i64, proof_token_id: i64 },
}

impl Protocol {
    pub fn supports(self, base: &Url) -> bool {
        match self {
            Self::Sub2apiLogin => base.path() == "/",
            Self::Models => true,
            Self::NewApiPat {
                user_id,
                proof_token_id,
            } => base.path() == "/" && user_id > 0 && proof_token_id > 0,
        }
    }

    pub fn classify(self, status: u16, body: &[u8]) -> Result<(), Verification> {
        use Verification::*;
        if matches!(status, 401 | 403) {
            return Err(Rejected);
        }
        if status == 400 && matches!(self, Self::Sub2apiLogin) {
            #[derive(Deserialize)]
            struct Reason<'a> {
                #[serde(borrow)]
                reason: Cow<'a, str>,
            }
            return match serde_json::from_slice::<Reason<'_>>(body) {
                Ok(value) if value.reason == "TURNSTILE_VERIFICATION_FAILED" => {
                    Err(VerificationRequired)
                }
                _ => Err(Unverified),
            };
        }
        if status != 200 {
            return Err(Unverified);
        }
        match self {
            Self::NewApiPat {
                user_id,
                proof_token_id,
            } => match classify_pat(body, proof_token_id, user_id) {
                Verdict::Approved => Ok(()),
                Verdict::Rejected => Err(Rejected),
                _ => Err(Unverified),
            },
            Self::Sub2apiLogin => {
                #[derive(Deserialize)]
                struct Login<'a> {
                    code: i64,
                    #[serde(borrow)]
                    data: Option<LoginData<'a>>,
                }
                #[derive(Deserialize)]
                struct LoginData<'a> {
                    access_token: &'a str,
                    #[serde(default, alias = "requires_2fa")]
                    require_2fa: bool,
                }
                let response: Login<'_> = serde_json::from_slice(body).map_err(|_| Unverified)?;
                if response.code != 0
                    || !response
                        .data
                        .is_some_and(|data| !data.require_2fa && !data.access_token.is_empty())
                {
                    return Err(Unverified);
                }
                Ok(())
            }
            Self::Models => {
                #[derive(Deserialize)]
                struct Models<'a> {
                    object: &'a str,
                    #[serde(borrow)]
                    data: Vec<Model<'a>>,
                }
                #[derive(Deserialize)]
                struct Model<'a> {
                    id: &'a str,
                }
                let response: Models<'_> = serde_json::from_slice(body).map_err(|_| Unverified)?;
                if response.object != "list"
                    || response.data.iter().any(|model| model.id.is_empty())
                {
                    return Err(Unverified);
                }
                Ok(())
            }
        }
    }

    pub async fn verify<F: Future<Output = bool> + Send>(
        self,
        base: &Url,
        account: Option<&Secret>,
        secret: &Secret,
        current: impl Fn() -> F + Send,
    ) -> Result<(), Verification> {
        use Verification::*;
        if normalize_base(base.as_str()).as_ref() != Some(base)
            || !self.supports(base)
            || !current().await
        {
            return Err(Unavailable);
        }
        if let Self::NewApiPat { user_id, .. } = self
            && (!is_native_pat(secret.as_str())
                || account.and_then(|value| value.parse::<i64>().ok()) != Some(user_id))
        {
            return Err(Rejected);
        }
        let attempt = async {
            let mut endpoint = base.clone();
            match self {
                Self::Sub2apiLogin => endpoint.set_path("/api/v1/auth/login"),
                Self::NewApiPat { proof_token_id, .. } => {
                    endpoint.set_path(&format!("/api/token/{proof_token_id}"))
                }
                Self::Models => {
                    let path = base.path().trim_end_matches('/');
                    endpoint.set_path(&if path.is_empty() {
                        "/v1/models".into()
                    } else {
                        format!("{path}/models")
                    });
                }
            }
            let addresses = resolve_public(base.host_str().ok_or(Unverified)?)
                .await
                .ok_or(Unverified)?;
            let client =
                pinned_https(&endpoint, &addresses, Duration::from_secs(5)).ok_or(Unverified)?;
            if !current().await {
                return Err(Unavailable);
            }
            let mut login_buffer = Zeroizing::new(Vec::new());
            let request = match self {
                Self::Sub2apiLogin => {
                    #[derive(serde::Serialize)]
                    struct Login<'a> {
                        email: &'a str,
                        password: &'a str,
                    }
                    serde_json::to_writer(
                        &mut *login_buffer,
                        &Login {
                            email: account.ok_or(Rejected)?.as_str(),
                            password: secret.as_str(),
                        },
                    )
                    .map_err(|_| Unverified)?;
                    let body = bytes::Bytes::from_owner(login_buffer);
                    client
                        .post(endpoint)
                        .header("Content-Type", "application/json")
                        .body(body)
                }
                Self::Models | Self::NewApiPat { .. } => {
                    client.get(endpoint).bearer_auth(secret.as_str())
                }
            };
            let mut response = request
                .header("Accept", "application/json")
                .header("Accept-Encoding", "identity")
                .send()
                .await
                .map_err(|_| Unverified)?;
            if !response
                .remote_addr()
                .is_some_and(|peer| addresses.contains(&peer) && public_address(peer.ip()))
            {
                return Err(Unverified);
            }
            let status = response.status().as_u16();
            if status != 200 && !(status == 400 && matches!(self, Self::Sub2apiLogin)) {
                return self.classify(status, &[]);
            }
            let response_limit = if matches!(self, Self::Models) {
                MAX_RESPONSE
            } else {
                16 * 1024
            };
            if response.headers().contains_key("content-encoding")
                || response
                    .content_length()
                    .is_some_and(|length| length > response_limit as u64)
                || !response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.split(';').next())
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
            {
                return Err(Unverified);
            }
            let mut body = Zeroizing::new(Vec::with_capacity(response_limit));
            while let Some(chunk) = response.chunk().await.map_err(|_| Unverified)? {
                if chunk.len() > response_limit.saturating_sub(body.len()) {
                    return Err(Unverified);
                }
                body.extend_from_slice(&chunk);
            }
            self.classify(status, &body)
        };
        tokio::time::timeout(Duration::from_secs(8), attempt)
            .await
            .unwrap_or(Err(Unverified))
    }
}
