use super::*;
#[test]
fn conservative_address_classes_and_whole_answer_validation() {
    for ip in [
        "0.0.0.0",
        "0.1.2.3",
        "10.0.0.1",
        "100.64.0.1",
        "100.127.255.255",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.0.0.9",
        "192.0.2.1",
        "192.31.196.1",
        "192.52.193.1",
        "192.88.99.1",
        "192.168.1.1",
        "192.175.48.1",
        "198.18.0.1",
        "198.19.255.255",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "239.255.255.255",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:8.8.8.8",
        "64:ff9b::808:808",
        "64:ff9b:1::1",
        "100::1",
        "2001::1",
        "2001:2::1",
        "2001:20::1",
        "2001:db8::1",
        "2002:808:808::1",
        "2620:4f:8000::1",
        "3fff::1",
        "fc00::1",
        "fd00::1",
        "fe80::1",
        "ff02::1",
    ] {
        assert!(!public(ip.parse().unwrap()), "{ip}");
    }
    for ip in [
        "1.1.1.1",
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.1",
        "172.15.255.255",
        "172.32.0.1",
        "2001:4860:4860::8888",
        "2606:4700:4700::1111",
    ] {
        assert!(public(ip.parse().unwrap()), "{ip}");
    }
    let good: SocketAddr = "8.8.8.8:8443".parse().unwrap();
    assert!(approved(vec![], 8443).is_err());
    assert!(approved(vec![good; MAX_ADDRESSES + 1], 8443).is_err());
    assert!(approved(vec![good, "127.0.0.1:8443".parse().unwrap()], 8443).is_err());
    assert!(approved(vec![good], 443).is_err());
    let scoped = SocketAddr::V6(std::net::SocketAddrV6::new(
        "2606:4700::1".parse().unwrap(),
        8443,
        0,
        3,
    ));
    assert!(approved(vec![scoped], 8443).is_err());
}
#[tokio::test]
async fn pinned_resolver_reuses_only_complete_approved_answer_without_fallback() {
    let addresses = approved(
        vec![
            "8.8.8.8:8443".parse().unwrap(),
            "[2606:4700:4700::1111]:8443".parse().unwrap(),
        ],
        8443,
    )
    .unwrap();
    let resolver = PinnedResolver {
        host: "approved.invalid".into(),
        addresses: addresses.clone(),
    };
    for _ in 0..2 {
        let resolved: Vec<_> = resolver
            .resolve("approved.invalid".parse().unwrap())
            .await
            .unwrap()
            .collect();
        assert_eq!(resolved, addresses);
    }
    assert!(
        resolver
            .resolve("different.invalid".parse().unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn expired_preparation_never_looks_up_or_builds_a_request() {
    struct Never;
    impl AddressResolver for Never {
        fn lookup<'a>(&'a self, _: &'a str, _: u16) -> Lookup<'a> {
            panic!("过期请求不得解析")
        }
    }
    let target = AuthorizedTarget::registered_https(
        crate::ModelBinding {
            line_id: "line".into(),
            group_id: "group".into(),
            request_model: "alias".into(),
            expected_model: "model".into(),
            mapping_version: "v1".into(),
        },
        "https://approved.invalid:8443/v1",
        "synthetic-only".into(),
        crate::Capabilities {
            text: true,
            html_drawing: false,
            image_generation: false,
        },
    )
    .unwrap();
    assert!(matches!(
        prepare(
            &target,
            &Never,
            &crate::upstream::client().unwrap(),
            Instant::now()
        )
        .await,
        Err(Reason::Timeout)
    ));
}
