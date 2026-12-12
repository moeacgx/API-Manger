use super::*;
use crate::closure::SourceSet;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;
use std::sync::Arc;

struct Fixture {
    material: Material,
    proof: SealProof,
    down_key: Ed25519KeyPair,
    up_key: Ed25519KeyPair,
}
fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}
fn hex(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}
fn fixture() -> Fixture {
    let down_key = key(17);
    let up_key = key(29);
    let record = json!({
        "source":"native_down", "key":"Downstream:request-1", "kind":"request",
        "occurred_at":150, "payload":{"synthetic":true}
    });
    let down_records_digest = digest(&json!([record.clone()])).unwrap();
    let empty_digest = digest(&json!([])).unwrap();
    let sources = vec![
        SourceSet {
            namespace: "native_down".into(),
            side: Side::Downstream,
            records_digest: down_records_digest,
            record_count: 1,
        },
        SourceSet {
            namespace: "native_up".into(),
            side: Side::Upstream,
            records_digest: empty_digest,
            record_count: 0,
        },
    ];
    let registration = json!({
        "target_key":"finance-target-a", "provenance":"observed",
        "registration_revision":7, "period_start":100, "period_end":200,
        "instance_id":4, "ledger_instance_id":"ledger-a", "channel_id":"channel-a",
        "group_id":"group-a", "requested_model":"model-a", "upstream_model":"upstream-a",
        "binding_generation":3, "purpose":"image", "billing_unit":"image", "currency":"CNY"
        ,"max_age_seconds":3600
    });
    let material = Material {
        target_key: "finance-target-a".into(),
        registration,
        snapshot_digest: hex(0xc3),
        records: vec![record],
        sources: sources.clone(),
    };
    let statements = sources
        .into_iter()
        .enumerate()
        .map(|(i, source)| NativeStatement {
            extent: if source.record_count == 0 {
                NativeExtent::ExplicitlyEmpty
            } else {
                NativeExtent::CompleteRecords
            },
            source,
            statement_identity_digest: hex(0x30 + i as u8),
            statement_evidence_digest: hex(0x40 + i as u8),
        })
        .collect();
    let proof = SealProof {
        seal_key: "synthetic-seal-01".into(),
        snapshot_digest: material.snapshot_digest.clone(),
        expires_at: 190,
        statements,
    };
    Fixture {
        material,
        proof,
        down_key,
        up_key,
    }
}
fn pin(f: &Fixture, allow_upstream_empty: bool) -> Arc<PinnedSources> {
    Arc::new(
        PinnedSources::install(
            &f.material.target_key,
            &f.material.registration,
            vec![
                TrustedSource::install(
                    "native_down",
                    Side::Downstream,
                    f.down_key.public_key().as_ref().try_into().unwrap(),
                    false,
                )
                .unwrap(),
                TrustedSource::install(
                    "native_up",
                    Side::Upstream,
                    f.up_key.public_key().as_ref().try_into().unwrap(),
                    allow_upstream_empty,
                )
                .unwrap(),
            ],
        )
        .unwrap(),
    )
}
fn signed(f: &Fixture, allow_upstream_empty: bool) -> SignedStatements {
    let pins = pin(f, allow_upstream_empty);
    let signatures = f
        .proof
        .statements
        .iter()
        .map(|statement| {
            let message = signing_message(
                &f.material,
                &f.proof,
                &statement.source.namespace,
                &statement.source.side,
            )
            .unwrap();
            let signer = if statement.source.side == Side::Downstream {
                &f.down_key
            } else {
                &f.up_key
            };
            SourceSignature::new(
                &statement.source.namespace,
                statement.source.side.clone(),
                signer.sign(&message).as_ref(),
            )
            .unwrap()
        })
        .collect();
    pins.receipt(SCHEMA, signatures).unwrap()
}

#[test]
fn exact_per_source_signatures_verify_and_explicit_empty_needs_separate_host_permission() {
    let f = fixture();
    assert!(signed(&f, true).verify(&f.material, &f.proof).is_ok());
    assert_eq!(
        signed(&f, false).verify(&f.material, &f.proof),
        Err(Error::Denied)
    );
    let verifier = signed(&f, true);
    for (target, mutate) in [
        (0, 0),
        (1, 0),
        (2, 0),
        (3, 0),
        (4, 0),
        (5, 0),
        (6, 0),
        (7, 0),
        (8, 0),
    ] {
        let mut material = f.material.clone();
        let mut proof = f.proof.clone();
        match target {
            0 => material.target_key.push('x'),
            1 => material.registration["registration_revision"] = json!(8),
            2 => material.registration["currency"] = json!("USD"),
            3 => material.registration["period_end"] = json!(201),
            4 => material.snapshot_digest = hex(0x55),
            5 => proof.seal_key.push('x'),
            6 => proof.expires_at += 1,
            7 => proof.statements[0].source.records_digest = hex(0x66),
            8 => proof.statements[1].statement_evidence_digest = hex(0x77),
            _ => unreachable!(),
        }
        if target == 4 {
            proof.snapshot_digest = material.snapshot_digest.clone();
        }
        assert!(
            verifier.verify(&material, &proof).is_err(),
            "{target} {mutate}"
        );
    }
    let mut wrong_identity = f.proof.clone();
    wrong_identity.statements[0].statement_identity_digest = hex(0x61);
    assert!(verifier.verify(&f.material, &wrong_identity).is_err());
    let mut wrong_namespace = f.proof.clone();
    wrong_namespace.statements[0].source.namespace = "other".into();
    assert!(verifier.verify(&f.material, &wrong_namespace).is_err());
    let mut wrong_side = f.proof.clone();
    wrong_side.statements[0].source.side = Side::Upstream;
    assert!(verifier.verify(&f.material, &wrong_side).is_err());
}

#[test]
fn two_nonshared_keys_are_bound_to_exact_source_and_scope() {
    let f = fixture();
    assert_ne!(
        f.down_key.public_key().as_ref(),
        f.up_key.public_key().as_ref()
    );
    let verifier = signed(&f, true);
    let mut extra = f.proof.clone();
    extra.statements.push(extra.statements[0].clone());
    assert!(verifier.verify(&f.material, &extra).is_err());
    let mut repeated = f.proof.clone();
    repeated.statements[1].source.namespace = repeated.statements[0].source.namespace.clone();
    assert!(verifier.verify(&f.material, &repeated).is_err());
    assert!(
        PinnedSources::install(
            &f.material.target_key,
            &f.material.registration,
            vec![
                TrustedSource::install(
                    "same",
                    Side::Downstream,
                    f.down_key.public_key().as_ref().try_into().unwrap(),
                    false,
                )
                .unwrap(),
                TrustedSource::install(
                    "same",
                    Side::Upstream,
                    f.up_key.public_key().as_ref().try_into().unwrap(),
                    true,
                )
                .unwrap(),
            ],
        )
        .is_err()
    );
    assert!(
        PinnedSources::install(
            &f.material.target_key,
            &f.material.registration,
            vec![
                TrustedSource::install(
                    "down",
                    Side::Downstream,
                    f.down_key.public_key().as_ref().try_into().unwrap(),
                    false,
                )
                .unwrap(),
                TrustedSource::install(
                    "up",
                    Side::Upstream,
                    f.down_key.public_key().as_ref().try_into().unwrap(),
                    true,
                )
                .unwrap(),
            ],
        )
        .is_err()
    );
}

#[test]
fn missing_extra_duplicate_wrong_key_and_unknown_schema_receipts_fail_closed() {
    let f = fixture();
    let pins = pin(&f, true);
    assert!(pins.clone().receipt(SCHEMA, vec![]).is_err());
    assert!(pins.clone().receipt("future-schema", vec![]).is_err());
    let msg = signing_message(&f.material, &f.proof, "native_down", &Side::Downstream).unwrap();
    let wrong = key(91);
    let bad =
        SourceSignature::new("native_down", Side::Downstream, wrong.sign(&msg).as_ref()).unwrap();
    let good_msg = signing_message(&f.material, &f.proof, "native_up", &Side::Upstream).unwrap();
    let good = SourceSignature::new(
        "native_up",
        Side::Upstream,
        f.up_key.sign(&good_msg).as_ref(),
    )
    .unwrap();
    assert!(
        pins.clone()
            .receipt(SCHEMA, vec![bad, good])
            .unwrap()
            .verify(&f.material, &f.proof)
            .is_err()
    );
    let down = SourceSignature::new(
        "native_down",
        Side::Downstream,
        f.down_key.sign(&msg).as_ref(),
    )
    .unwrap();
    let upmsg = signing_message(&f.material, &f.proof, "native_up", &Side::Upstream).unwrap();
    let up =
        SourceSignature::new("native_up", Side::Upstream, f.up_key.sign(&upmsg).as_ref()).unwrap();
    let swapped = vec![
        SourceSignature::new(
            "native_down",
            Side::Downstream,
            f.up_key.sign(&msg).as_ref(),
        )
        .unwrap(),
        SourceSignature::new(
            "native_up",
            Side::Upstream,
            f.down_key.sign(&upmsg).as_ref(),
        )
        .unwrap(),
    ];
    assert!(
        pin(&f, true)
            .receipt(SCHEMA, swapped)
            .unwrap()
            .verify(&f.material, &f.proof)
            .is_err()
    );
    let duplicate = SourceSignature::new(
        "native_down",
        Side::Downstream,
        f.down_key.sign(&msg).as_ref(),
    )
    .unwrap();
    assert!(pins.receipt(SCHEMA, vec![down, up, duplicate]).is_err());
}

#[test]
fn envelope_mutations_and_registration_scope_cannot_be_reused() {
    let f = fixture();
    let verifier = signed(&f, true);
    let mut altered = f.material.clone();
    altered.registration["requested_model"] = json!("model-b");
    assert!(verifier.verify(&altered, &f.proof).is_err());
    altered = f.material.clone();
    altered.registration["purpose"] = json!("chat");
    assert!(verifier.verify(&altered, &f.proof).is_err());
    altered = f.material.clone();
    altered.registration["binding_generation"] = json!(4);
    assert!(verifier.verify(&altered, &f.proof).is_err());
    let mut proof = f.proof.clone();
    proof.snapshot_digest = hex(0x12);
    assert!(verifier.verify(&f.material, &proof).is_err());
    let mut bad = f.proof.clone();
    bad.statements[0].extent = NativeExtent::ExplicitlyEmpty;
    assert!(verifier.verify(&f.material, &bad).is_err());
}

#[test]
fn oversized_registration_is_rejected_before_signing_or_hashing() {
    let f = fixture();
    let mut registration = f.material.registration.clone();
    let mut nested = json!("end");
    for _ in 0..40 {
        nested = json!({"deep":nested});
    }
    registration["untrusted_extra"] = nested;
    let trusted = vec![
        TrustedSource::install(
            "native_down",
            Side::Downstream,
            f.down_key.public_key().as_ref().try_into().unwrap(),
            false,
        )
        .unwrap(),
        TrustedSource::install(
            "native_up",
            Side::Upstream,
            f.up_key.public_key().as_ref().try_into().unwrap(),
            true,
        )
        .unwrap(),
    ];
    assert!(PinnedSources::install(&f.material.target_key, &registration, trusted).is_err());
}

#[test]
fn noncanonical_and_small_order_keys_and_signature_points_are_rejected() {
    let f = fixture();
    let verifier = signed(&f, true);
    let mut identity = [0; 32];
    identity[0] = 1;
    for point in [identity, [0; 32]] {
        assert!(!canonical_non_small_order_point(&point));
        assert!(TrustedSource::install("bad", Side::Downstream, point, false).is_err());
    }
    let msg = signing_message(&f.material, &f.proof, "native_down", &Side::Downstream).unwrap();
    let signature = f.down_key.sign(&msg);
    let mut bytes = signature.as_ref().to_vec();
    bytes[..32].fill(0);
    bytes[0] = 1;
    let malformed = SourceSignature::new("native_down", Side::Downstream, &bytes).unwrap();
    let good_up_message =
        signing_message(&f.material, &f.proof, "native_up", &Side::Upstream).unwrap();
    let up = SourceSignature::new(
        "native_up",
        Side::Upstream,
        f.up_key.sign(&good_up_message).as_ref(),
    )
    .unwrap();
    let pinned = pin(&f, true).receipt(SCHEMA, vec![malformed, up]).unwrap();
    assert_eq!(pinned.verify(&f.material, &f.proof), Err(Error::Denied));
    assert!(verifier.verify(&f.material, &f.proof).is_ok());
}
