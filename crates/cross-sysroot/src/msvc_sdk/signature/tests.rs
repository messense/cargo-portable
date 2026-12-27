use super::*;
use crate::msvc_sdk::{CHANNEL_URL, catalog::Channel};

#[test]
fn a_matching_body_digest_alone_does_not_authenticate_the_manifest() {
    let body = r#"{"info":{"manifestType":"installer","manifestName":"VisualStudio","productLine":"Dev18","productSemanticVersion":"18.1","buildVersion":"18.1"},"#;
    let signature = serde_json::json!({
        "signInfo": {"signatureMethod":"sha256RSA_cng", "digestMethod":"sha256",
                     "digestValue":STANDARD.encode(Sha256::digest(body)), "canonicalization":""},
        "signatureValue":"AA==",
        "keyInfo":{"keyValue":{"rsaKeyValue":{"modulus":"AA==","exponent":"AQAB"}},
                   "x509Data":["AA==","AQ=="]}
    });
    let signed = format!(r#"{body}"signature":{signature}"#);
    for (json, reason) in [
        (format!("{signed}}}"), "unexpected Microsoft root"),
        (format!(" {signed}}}"), "signed content digest mismatch"),
        (
            format!(r#"{signed},"packages":[]}}"#),
            "signature must be the last",
        ),
        (format!(r#"{signed},"signature":{{}}}}"#), "duplicate field"),
    ] {
        let err = verify(json.as_bytes()).err().unwrap();
        assert!(err.to_string().contains(reason), "{err}");
    }
}

#[test]
#[ignore = "downloads Visual Studio channel and package manifests from Microsoft"]
fn live_signed_catalog() -> Result<()> {
    let channel = crate::download::fetch(CHANNEL_URL)?;
    let parsed: Channel = serde_json::from_slice(&channel)?;
    let item = parsed.items.iter().find(|i| i.kind == "Manifest").unwrap();
    let mut catalog = crate::download::fetch(&item.payloads[0].url)?;
    verify_catalog(&channel, &catalog, item)?;
    // A genuine channel signature cannot substitute for a catalog signature.
    assert!(verify_catalog(&channel, &channel, item).is_err());
    let raw = serde_json::from_slice::<Envelope>(&catalog)?
        .signature
        .get();
    let signature: Signature = serde_json::from_str(raw)?;
    let offset = raw.as_ptr() as usize - catalog.as_ptr() as usize
        + raw.find(&signature.signature_value).unwrap();
    catalog[offset] = if catalog[offset] == b'A' { b'B' } else { b'A' };
    assert!(verify_catalog(&channel, &catalog, item).is_err());
    Ok(())
}
