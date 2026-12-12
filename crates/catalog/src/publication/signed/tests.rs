use super::*;
use chrono::{DateTime, Duration, Utc};
use ring::signature::{Ed25519KeyPair, KeyPair};

fn signing_key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}
fn pin(key: &Ed25519KeyPair, origin: OriginPermission) -> PinnedPublisher {
    PinnedPublisher::install(
        "站点/one",
        "group:一",
        "native_publisher",
        key.public_key().as_ref().try_into().unwrap(),
        origin,
    )
    .unwrap()
}
fn facts() -> (PublicationFact, PublicationClaim) {
    let time = DateTime::<Utc>::from_timestamp_micros(1_800_000_000_123_456).unwrap();
    (
        PublicationFact {
            site_id: "站点/one".into(),
            group_id: "group:一".into(),
            event_id: "event-1".into(),
            group_version: 2,
            generation: 1,
            before_listed: false,
            after_listed: true,
            predecessor_kind: "tracking_started".into(),
            predecessor: Some("start-1".into()),
            recorded_at: time,
        },
        PublicationClaim {
            event_id: "event-1".into(),
            source_version: 1,
            operation_digest: "a".repeat(64),
            evidence_digest: "b".repeat(64),
            occurred_at: time - Duration::seconds(1),
            complete_from_origin: true,
        },
    )
}
#[test]
fn signed_registration_and_publication_use_pinned_key_and_distinct_domains() {
    let key = signing_key(7);
    let publisher = pin(&key, OriginPermission::CompleteHistory);
    let registration = key.sign(&publisher.source_message(1).unwrap());
    let source = publisher
        .source_authority(1, registration.as_ref())
        .unwrap();
    assert!(source.authorize_source_version(publisher.scope(), 1));
    assert!(
        !source.authorize_source(publisher.scope()),
        "无版本旧回调必须拒绝"
    );
    assert!(
        !source.authorize_source_version(publisher.scope(), 3),
        "撤权后新代数不可复用旧声明"
    );
    for field in 0..4 {
        let mut wrong = publisher.scope().clone();
        match field {
            0 => wrong.site_id.push('x'),
            1 => wrong.group_id.push('x'),
            2 => wrong.namespace.push('x'),
            _ => wrong.authority_digest = "c".repeat(64),
        };
        assert!(!source.authorize_source_version(&wrong, 1));
    }
    let (fact, claim) = facts();
    let signature = key.sign(&publisher.publication_message(&fact, &claim).unwrap());
    let publication = publisher.publication_authority(signature.as_ref()).unwrap();
    assert!(publication.verify(publisher.scope(), &fact, &claim));
    assert!(!source.verify(publisher.scope(), &fact, &claim));
    assert!(!publication.authorize_source_version(publisher.scope(), 1));
    assert!(
        !publisher
            .publication_authority(registration.as_ref())
            .unwrap()
            .verify(publisher.scope(), &fact, &claim)
    );
    assert!(
        !publisher
            .source_authority(1, signature.as_ref())
            .unwrap()
            .authorize_source_version(publisher.scope(), 1)
    );
    assert_eq!(
        super::super::classification(
            claim.complete_from_origin,
            &fact.predecessor_kind,
            fact.generation
        ),
        "first_publication"
    );
}
#[test]
fn every_signed_fact_claim_and_scope_field_is_binding() {
    let key = signing_key(7);
    let publisher = pin(&key, OriginPermission::CompleteHistory);
    let (fact, claim) = facts();
    let signature = key.sign(&publisher.publication_message(&fact, &claim).unwrap());
    let authority = publisher.publication_authority(signature.as_ref()).unwrap();
    for field in 0..16 {
        let (mut fact, mut claim) = facts();
        match field {
            0 => fact.site_id.push('x'),
            1 => fact.group_id.push('x'),
            2 => fact.event_id.push('x'),
            3 => fact.group_version += 1,
            4 => fact.generation += 1,
            5 => fact.before_listed = true,
            6 => fact.after_listed = false,
            7 => fact.predecessor_kind = "legacy_state".into(),
            8 => fact.predecessor = Some("start-2".into()),
            9 => fact.predecessor = None,
            10 => fact.recorded_at += Duration::microseconds(1),
            11 => claim.event_id.push('x'),
            12 => claim.source_version += 2,
            13 => claim.operation_digest = "c".repeat(64),
            14 => claim.evidence_digest = "c".repeat(64),
            15 => claim.occurred_at += Duration::microseconds(1),
            _ => unreachable!(),
        };
        assert!(
            !authority.verify(publisher.scope(), &fact, &claim),
            "字段{field}"
        );
    }
    let (fact, mut claim) = facts();
    claim.complete_from_origin = false;
    assert!(!authority.verify(publisher.scope(), &fact, &claim));
    for field in 0..4 {
        let mut scope = publisher.scope().clone();
        match field {
            0 => scope.site_id.push('x'),
            1 => scope.group_id.push('x'),
            2 => scope.namespace.push('x'),
            _ => scope.authority_digest = "d".repeat(64),
        };
        assert!(!authority.verify(&scope, &fact, &claim));
    }
}
#[test]
fn origin_permission_is_independent_and_legacy_cannot_be_promoted() {
    let key = signing_key(7);
    let complete = pin(&key, OriginPermission::CompleteHistory);
    let ordinary = pin(&key, OriginPermission::EventsOnly);
    assert_ne!(
        complete.scope().authority_digest,
        ordinary.scope().authority_digest
    );
    let (mut fact, mut claim) = facts();
    let origin_signature = key.sign(&complete.publication_message(&fact, &claim).unwrap());
    assert!(ordinary.publication_message(&fact, &claim).is_err());
    assert!(
        !ordinary
            .publication_authority(origin_signature.as_ref())
            .unwrap()
            .verify(ordinary.scope(), &fact, &claim)
    );
    claim.complete_from_origin = false;
    let signature = key.sign(&ordinary.publication_message(&fact, &claim).unwrap());
    assert!(
        ordinary
            .publication_authority(signature.as_ref())
            .unwrap()
            .verify(ordinary.scope(), &fact, &claim)
    );
    assert_eq!(
        super::super::classification(false, &fact.predecessor_kind, fact.generation),
        "verified_publication"
    );
    for kind in ["legacy_state", "unlisted"] {
        fact.predecessor_kind = kind.into();
        fact.generation = if kind == "unlisted" { 2 } else { 1 };
        claim.complete_from_origin = true;
        assert!(complete.publication_message(&fact, &claim).is_err());
        assert!(
            !complete
                .publication_authority(origin_signature.as_ref())
                .unwrap()
                .verify(complete.scope(), &fact, &claim)
        );
        claim.complete_from_origin = false;
        let signature = key.sign(&ordinary.publication_message(&fact, &claim).unwrap());
        assert!(
            ordinary
                .publication_authority(signature.as_ref())
                .unwrap()
                .verify(ordinary.scope(), &fact, &claim)
        );
    }
}
#[test]
fn malformed_wrong_key_signature_and_noncanonical_scalar_are_rejected() {
    let key = signing_key(7);
    let wrong = signing_key(9);
    let publisher = pin(&key, OriginPermission::CompleteHistory);
    let (fact, claim) = facts();
    let message = publisher.publication_message(&fact, &claim).unwrap();
    let signature = key.sign(&message);
    let authority = publisher.publication_authority(signature.as_ref()).unwrap();
    let other = pin(&wrong, OriginPermission::CompleteHistory);
    assert!(
        !other
            .publication_authority(signature.as_ref())
            .unwrap()
            .verify(other.scope(), &fact, &claim)
    );
    assert!(
        !publisher
            .publication_authority(wrong.sign(&message).as_ref())
            .unwrap()
            .verify(publisher.scope(), &fact, &claim)
    );
    for length in [0, 1, 32, 63, 65, 4097] {
        assert!(publisher.publication_authority(&vec![0; length]).is_err());
    }
    for byte in 0..64 {
        let mut bad = signature.as_ref().to_vec();
        bad[byte] ^= 1;
        assert!(!publisher.publication_authority(&bad).unwrap().verify(
            publisher.scope(),
            &fact,
            &claim
        ));
    }
    let mut bad = signature.as_ref().to_vec();
    bad[32..].fill(255);
    assert!(!publisher.publication_authority(&bad).unwrap().verify(
        publisher.scope(),
        &fact,
        &claim
    ));
    let mut bad = signature.as_ref().to_vec();
    bad[..32].fill(0);
    bad[0] = 1;
    assert!(!publisher.publication_authority(&bad).unwrap().verify(
        publisher.scope(),
        &fact,
        &claim
    ));
    assert!(authority.verify(publisher.scope(), &fact, &claim));
}
#[test]
fn canonical_encoding_has_bounds_microseconds_and_no_text_concatenation_ambiguity() {
    let key = signing_key(7);
    let publisher = pin(&key, OriginPermission::CompleteHistory);
    let (mut fact, mut claim) = facts();
    let source = publisher.source_message(1).unwrap();
    assert!(source.starts_with(SOURCE_DOMAIN));
    let offset = SOURCE_DOMAIN.len();
    assert_eq!(
        &source[offset..offset + 4],
        &(publisher.scope().site_id.len() as u32).to_be_bytes()
    );
    assert_eq!(
        &source[source.len() - 9..source.len() - 1],
        &1_i64.to_be_bytes()
    );
    assert_eq!(source.last(), Some(&1));
    let original = publisher.publication_message(&fact, &claim).unwrap();
    assert!(original.len() < MAX_SIGNED_MESSAGE_BYTES);
    fact.recorded_at += Duration::nanoseconds(1);
    assert!(publisher.publication_message(&fact, &claim).is_err());
    fact.recorded_at -= Duration::nanoseconds(1);
    claim.occurred_at += Duration::nanoseconds(1);
    assert!(publisher.publication_message(&fact, &claim).is_err());
    assert!(publisher.source_message(0).is_err());
    let public = key.public_key().as_ref().try_into().unwrap();
    let a =
        PinnedPublisher::install("a", "bc", "pub", public, OriginPermission::EventsOnly).unwrap();
    let b =
        PinnedPublisher::install("ab", "c", "pub", public, OriginPermission::EventsOnly).unwrap();
    assert_ne!(a.scope().authority_digest, b.scope().authority_digest);
    assert_ne!(a.source_message(1).unwrap(), b.source_message(1).unwrap());
    assert!(
        PinnedPublisher::install(
            &"x".repeat(257),
            "g",
            "pub",
            public,
            OriginPermission::EventsOnly
        )
        .is_err()
    );
    for (before, after) in [(false, false), (true, true), (true, false)] {
        let (mut fact, claim) = facts();
        fact.before_listed = before;
        fact.after_listed = after;
        assert!(publisher.publication_message(&fact, &claim).is_err());
    }
}
#[test]
fn strict_point_filter_rejects_noncanonical_and_small_order_encodings() {
    let mut one = [0; 32];
    one[0] = 1;
    let mut prime = [255; 32];
    prime[0] = 0xed;
    prime[31] = 0x7f;
    let mut minus_one = prime;
    minus_one[0] -= 1;
    for point in [[0; 32], one, minus_one, prime, [255; 32]] {
        for sign in [0, 0x80] {
            let mut point = point;
            point[31] |= sign;
            assert!(!canonical_non_small_order_point(&point));
            assert!(
                PinnedPublisher::install("s", "g", "pub", point, OriginPermission::EventsOnly)
                    .is_err()
            );
        }
    }
    for text in [
        "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05",
        "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a",
    ] {
        let mut point = [0; 32];
        for (i, byte) in point.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap();
        }
        assert!(!canonical_non_small_order_point(&point));
        point[31] |= 0x80;
        assert!(!canonical_non_small_order_point(&point));
    }
    assert!(canonical_non_small_order_point(
        signing_key(7).public_key().as_ref().try_into().unwrap()
    ));
}
