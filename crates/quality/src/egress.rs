//! 正式目标的单样本地址审核与固定解析；不公开目的地或答案集的 Debug。
use crate::{EvidenceSource, Reason, upstream::AuthorizedTarget};
use reqwest::{
    Client,
    dns::{Addrs, Name, Resolve, Resolving},
};
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    time::Instant,
};

pub(crate) const MAX_ADDRESSES: usize = 16;
type Lookup<'a> = Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, Reason>> + Send + 'a>>;
pub(crate) trait AddressResolver: Send + Sync {
    fn lookup<'a>(&'a self, host: &'a str, port: u16) -> Lookup<'a>;
}
pub(crate) struct SystemResolver;
impl AddressResolver for SystemResolver {
    fn lookup<'a>(&'a self, host: &'a str, port: u16) -> Lookup<'a> {
        Box::pin(async move {
            let addresses = tokio::net::lookup_host((host, port))
                .await
                .map_err(|_| Reason::RequestError)?;
            // 多取一个只用于拒绝超限，绝不截断后放行。
            Ok(addresses.take(MAX_ADDRESSES + 1).collect())
        })
    }
}
fn v4_prefix(ip: u32, base: u32, bits: u32) -> bool {
    ip >> (32 - bits) == base >> (32 - bits)
}
fn v6_prefix(ip: u128, base: u128, bits: u32) -> bool {
    ip >> (128 - bits) == base >> (128 - bits)
}
/// 保守公网集合；特殊用途即便个别可路由也不用于携密钥的试测。
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let n = u32::from(ip);
            ![
                (0x00000000, 8),
                (0x0a000000, 8),
                (0x64400000, 10),
                (0x7f000000, 8),
                (0xa9fe0000, 16),
                (0xac100000, 12),
                (0xc0000000, 24),
                (0xc0000200, 24),
                (0xc01fc400, 24),
                (0xc034c100, 24),
                (0xc0586300, 24),
                (0xc0a80000, 16),
                (0xc0af3000, 24),
                (0xc6120000, 15),
                (0xc6336400, 24),
                (0xcb007100, 24),
                (0xe0000000, 3),
            ]
            .iter()
            .any(|&(base, bits)| v4_prefix(n, base, bits))
        }
        IpAddr::V6(ip) => {
            let n = u128::from(ip);
            // 只接受全球单播2000::/3，再排除协议/转换、文档和特殊用途块。
            v6_prefix(n, 0x2000u128 << 112, 3)
                && ![
                    (0x2001u128 << 112, 23),
                    (0x20010db8u128 << 96, 32),
                    (0x2002u128 << 112, 16),
                    (0x3fffu128 << 112, 20),
                    (0x2620004f8000u128 << 80, 48),
                ]
                .iter()
                .any(|&(base, bits)| v6_prefix(n, base, bits))
        }
    }
}
fn approved(addresses: Vec<SocketAddr>, port: u16) -> Result<Vec<SocketAddr>, Reason> {
    if addresses.is_empty()
        || addresses.len() > MAX_ADDRESSES
        || addresses.iter().any(|a| {
            a.port() != port
                || !public(a.ip())
                || matches!(a,SocketAddr::V6(v6) if v6.scope_id()!=0 || v6.flowinfo()!=0)
        })
    {
        return Err(Reason::AuthorizationDenied);
    }
    Ok(addresses)
}
struct PinnedResolver {
    host: String,
    addresses: Vec<SocketAddr>,
}
impl Resolve for PinnedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let result: Result<Addrs, Box<dyn std::error::Error + Send + Sync>> =
            if name.as_str() == self.host {
                Ok(Box::new(self.addresses.clone().into_iter()))
            } else {
                Err(Box::new(std::io::Error::from(
                    std::io::ErrorKind::PermissionDenied,
                )))
            };
        Box::pin(async move { result })
    }
}
pub(crate) async fn prepare(
    target: &AuthorizedTarget,
    resolver: &dyn AddressResolver,
    fixture_client: &Client,
    deadline: Instant,
) -> Result<Client, Reason> {
    if Instant::now() >= deadline {
        return Err(Reason::Timeout);
    }
    if target.source == EvidenceSource::ProtocolFixture {
        return Ok(fixture_client.clone());
    }
    if target.source != EvidenceSource::AuthorizedTrial {
        return Err(Reason::AuthorizationDenied);
    }
    let base = &target.registered_base;
    let host = base.host_str().ok_or(Reason::AuthorizationDenied)?;
    let port = base
        .port_or_known_default()
        .ok_or(Reason::AuthorizationDenied)?;
    let addresses = match base.host().ok_or(Reason::AuthorizationDenied)? {
        url::Host::Ipv4(ip) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
        url::Host::Ipv6(ip) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
        url::Host::Domain(_) => {
            tokio::time::timeout_at(deadline.into(), resolver.lookup(host, port))
                .await
                .map_err(|_| Reason::Timeout)??
        }
    };
    let addresses = approved(addresses, port)?;
    let client = crate::upstream::client_builder()
        .dns_resolver(Arc::new(PinnedResolver {
            host: host.into(),
            addresses,
        }))
        .https_only(true)
        .build()
        .map_err(|_| Reason::RequestError)?;
    if Instant::now() >= deadline {
        return Err(Reason::Timeout);
    }
    Ok(client)
}

#[cfg(test)]
mod tests;
