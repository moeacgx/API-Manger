use super::*;

#[cfg(feature = "postgres-integration")]
fn draft() -> Draft {
    Draft {
        account_id: None,
        expected_version: 4,
        api_base_url: "https://api.example.org/v1/".into(),
        method: MethodKind::Account,
        account: Some(Secret::new("synthetic@example.org".into())),
        secret: Secret::new("synthetic-passphrase".into()),
    }
}

#[test]
fn only_the_exact_structured_account_reason_has_challenge_semantics() {
    let body = br#"{"reason":"TURNSTILE_VERIFICATION_FAILED"}"#;
    for (protocol, status, bytes, expected) in [
        (Protocol::Sub2apiLogin, 400, body.as_slice(), Failure::VerificationRequired),
        (Protocol::Sub2apiLogin, 422, body.as_slice(), Failure::Unverified),
        (Protocol::Models, 400, body.as_slice(), Failure::Unverified),
        (Protocol::Sub2apiLogin, 400, br#"{"message":"TURNSTILE_VERIFICATION_FAILED"}"#, Failure::Unverified),
        (Protocol::Sub2apiLogin, 400, br#"{"reason":"turnstile_verification_failed"}"#, Failure::Unverified),
        (Protocol::Sub2apiLogin, 400, br#"{"data":{"reason":"TURNSTILE_VERIFICATION_FAILED"}}"#, Failure::Unverified),
        (Protocol::Sub2apiLogin, 400, br#"{"reason":"TURNSTILE_VERIFICATION_FAILED","reason":"TURNSTILE_VERIFICATION_FAILED"}"#, Failure::Unverified),
        (Protocol::Sub2apiLogin, 400, b"TURNSTILE_VERIFICATION_FAILED", Failure::Unverified),
        (Protocol::Sub2apiLogin, 401, body.as_slice(), Failure::Rejected),
    ] {
        assert_eq!(protocol.classify(status, bytes).map_err(Failure::from), Err(expected));
    }
}

#[test]
fn successful_protocol_responses_are_not_interchangeable() {
    let login = br#"{"code":0,"data":{"access_token":"synthetic-only"}}"#;
    let models = br#"{"object":"list","data":[{"id":"synthetic-model"}]}"#;
    let pat = br#"{"success":true,"data":{"id":12,"user_id":34}}"#;
    let pat_protocol = Protocol::NewApiPat {
        user_id: 34,
        proof_token_id: 12,
    };
    for (protocol, correct, incorrect) in [
        (Protocol::Sub2apiLogin, login.as_slice(), models.as_slice()),
        (Protocol::Models, models.as_slice(), pat.as_slice()),
        (pat_protocol, pat.as_slice(), login.as_slice()),
    ] {
        assert!(protocol.classify(200, correct).is_ok());
        assert_eq!(
            protocol.classify(200, incorrect),
            Err(Verification::Unverified)
        );
        assert_eq!(
            protocol.classify(302, correct),
            Err(Verification::Unverified)
        );
    }
    assert_eq!(
        pat_protocol.classify(200, br#"{"success":true,"data":{"id":12,"user_id":35}}"#),
        Err(Verification::Rejected)
    );
    assert_eq!(
        Protocol::Sub2apiLogin.classify(
            200,
            br#"{"code":0,"data":{"requires_2fa":true,"access_token":"synthetic-only"}}"#
        ),
        Err(Verification::Unverified)
    );
}

#[test]
fn url_normalization_never_accepts_invisible_destination_changes() {
    assert_eq!(
        normalize_url("HTTPS://API.Example.org:443/v1/")
            .unwrap()
            .as_str(),
        "https://api.example.org/v1"
    );
    for address in [
        "http://api.example.org/v1",
        "https://api.example.org:444/v1",
        "https://user@api.example.org/v1",
        "https://@api.example.org/v1",
        "https://api.example.org/v1?token=not-allowed",
        "https://api.example.org/v1#fragment",
        "https://api.example.org/v1//",
        "https://api.example.org/secret/../v1",
        "https://api.example.org/%2e/v1",
        "https://api.example.org\\v1",
        "https://api.example.org/v1\n",
        "https://127.0.0.1/v1",
        "https://node.internal/v1",
    ] {
        assert!(normalize_url(address).is_err(), "{address}");
    }
}

#[cfg(feature = "postgres-integration")]
#[test]
fn proof_and_ciphertext_are_bound_to_exact_context() {
    let keys = KeyRing::from_test_config(Secret::new(format!("1;1:{}", "07".repeat(32)))).unwrap();
    let base = normalize_url("https://api.example.org/v1").unwrap();
    let input = draft();
    let grant = Grant {
        generation: 9,
        platform: Platform::Sub2api,
        expires_at: chrono::DateTime::from_timestamp(200, 0).unwrap(),
        expected_user_id: None,
        proof_token_id: None,
    };
    let initial = Binding {
        site_id: "site-a",
        account_id: None,
        account_id: None,
        cookie: "session-a",
        url: &base,
        draft: &input,
        grant: &grant,
    };
    let proof = initial.issue(&keys, 100).unwrap();
    let proof_text = &proof.proof;
    assert_eq!(initial.check(&keys, proof_text, 100), Ok(100));
    assert_eq!(
        initial.check(&keys, proof_text, proof.expires_at.timestamp()),
        Err(Failure::TestRequired)
    );
    assert_eq!(
        Binding {
            site_id: "site-b",
            ..initial
        }
        .check(&keys, proof_text, 100),
        Err(Failure::TestRequired)
    );
    assert_eq!(
        Binding {
            cookie: "session-b",
            ..initial
        }
        .check(&keys, proof_text, 100),
        Err(Failure::TestRequired)
    );
    let other_base = normalize_url("https://api.example.org/v2").unwrap();
    assert_eq!(
        Binding {
            url: &other_base,
            ..initial
        }
        .check(&keys, proof_text, 100),
        Err(Failure::TestRequired)
    );
    let new_grant = Grant {
        generation: 10,
        ..grant
    };
    assert_eq!(
        Binding {
            grant: &new_grant,
            ..initial
        }
        .check(&keys, proof_text, 100),
        Err(Failure::TestRequired)
    );
    for changed in [
        Draft {
            expected_version: 5,
            ..draft()
        },
        Draft {
            method: MethodKind::Key,
            ..draft()
        },
        Draft {
            account: Some(Secret::new("other@example.org".into())),
            ..draft()
        },
        Draft {
            secret: Secret::new("other-secret".into()),
            ..draft()
        },
    ] {
        assert_eq!(
            Binding {
                draft: &changed,
                ..initial
            }
            .check(&keys, proof_text, 100),
            Err(Failure::TestRequired)
        );
    }
    let ciphertext = seal(&keys, "site-a", "", &base, &input, 5).unwrap();
    let aad = connection_aad("site-a", "", &base, MethodKind::Account, 5);
    assert!(keys.open_site_connection(&aad, &ciphertext).is_ok());
    for aad in [
        connection_aad("site-b", "", &base, MethodKind::Account, 5),
        connection_aad("site-a", "", &other_base, MethodKind::Account, 5),
        connection_aad("site-a", "", &base, MethodKind::Key, 5),
        connection_aad("site-a", "", &base, MethodKind::Account, 6),
        connection_aad("site-a", "account-a", &base, MethodKind::Account, 5),
    ] {
        assert!(keys.open_site_connection(&aad, &ciphertext).is_err());
    }
}
