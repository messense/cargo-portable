//! Authenticate a signed Visual Studio catalog when its published file hash differs.
//! The Windows installer signs a custom JSON representation, not the entire file.

use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustls_pki_types::{CertificateDer, UnixTime};
use serde::Deserialize;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use x509_cert::der::{Decode, asn1::ObjectIdentifier};
use x509_cert::ext::pkix::{ExtendedKeyUsage, KeyUsage};

use super::ChannelItem;

// https://www.microsoft.com/pki/certs/MicRooCerAut2011_2011_03_22.crt
const MICROSOFT_ROOT_2011: &str =
    "847df6a78497943f27fc72eb93f9a637320a02b561d0a91b09e87a7807ed7c61";
const CODE_SIGNING: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.3");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    manifest_type: String,
    manifest_name: String,
    product_line: String,
    product_semantic_version: String,
    build_version: String,
}

pub(super) fn verify_catalog(channel: &[u8], catalog: &[u8], item: &ChannelItem) -> Result<()> {
    let channel = verify(channel).context("invalid Visual Studio channel signature")?;
    let catalog = verify(catalog).context("invalid Visual Studio catalog signature")?;
    // A valid signature on a different product or an earlier release is insufficient.
    ensure!(
        item.id == "Microsoft.VisualStudio.Manifests.VisualStudio"
            && item.payloads.len() == 1
            && item.version == channel.build_version
            && channel.manifest_type == "channel"
            && channel.manifest_name == "VisualStudio.18.Release"
            && channel.product_line == "Dev18"
            && catalog.manifest_type == "installer"
            && catalog.manifest_name == "VisualStudio"
            && catalog.product_line == channel.product_line
            && catalog.product_semantic_version == channel.product_semantic_version
            && catalog.build_version == channel.build_version,
        "signed catalog does not match the Visual Studio 18 release channel"
    );
    Ok(())
}

#[derive(Deserialize)]
struct Envelope<'a> {
    info: Release,
    #[serde(borrow)]
    signature: &'a RawValue,
}

fn verify(bytes: &[u8]) -> Result<Release> {
    let envelope: Envelope = serde_json::from_slice(bytes)?;
    // RawValue borrows the exact JSON token. Serde rejects duplicate signature
    // fields. No unsigned fields may follow it, even if they look like metadata.
    let raw = envelope.signature.get();
    let start = raw.as_ptr() as usize - bytes.as_ptr() as usize;
    ensure!(
        std::str::from_utf8(&bytes[start + raw.len()..])?.trim() == "}",
        "signature must be the last member"
    );
    let comma = bytes[..start]
        .iter()
        .rposition(|&b| b == b',')
        .context("missing signature delimiter")?;
    let signature: Signature = serde_json::from_str(raw)?;
    signature.verify(&bytes[..=comma])?;
    Ok(envelope.info)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Signature {
    sign_info: SignInfo,
    signature_value: String,
    key_info: KeyInfo,
    // Require current certificate validity, regardless of any countersignature.
    #[serde(default, rename = "counterSign")]
    _counter_sign: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignInfo {
    signature_method: String,
    digest_method: String,
    digest_value: String,
    canonicalization: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeyInfo {
    key_value: KeyValue,
    x509_data: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeyValue {
    rsa_key_value: RsaKey,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RsaKey {
    modulus: String,
    exponent: String,
}

impl Signature {
    fn verify(&self, body: &[u8]) -> Result<()> {
        let info = &self.sign_info;
        ensure!(
            info.signature_method == "sha256RSA_cng"
                && info.digest_method == "sha256"
                && info.canonicalization.is_empty(),
            "unsupported Visual Studio signature format"
        );
        ensure!(
            info.digest_value == STANDARD.encode(Sha256::digest(body)),
            "signed content digest mismatch"
        );
        let rsa = &self.key_info.key_value.rsa_key_value;
        // Only base64 strings may enter the fixed signed representation. Use
        // the authenticated certificate's public key, never these JSON values.
        STANDARD.decode(&rsa.modulus)?;
        STANDARD.decode(&rsa.exponent)?;
        let chain = &self.key_info.x509_data;
        ensure!(
            (2..=8).contains(&chain.len()),
            "invalid signing chain length"
        );
        let certs = chain
            .iter()
            .map(|s| STANDARD.decode(s).map(CertificateDer::from))
            .collect::<Result<Vec<_>, _>>()?;
        let (root, path) = certs.split_last().unwrap();
        ensure!(
            crate::data::hex_sha256(root) == MICROSOFT_ROOT_2011,
            "unexpected Microsoft root certificate"
        );
        let signer = webpki::EndEntityCert::try_from(&path[0])?;
        // The intermediate need not have an EKU. Require code signing on the
        // leaf explicitly and enforce any restrictions on the rest of the path.
        signer.verify_for_usage(
            webpki::ALL_VERIFICATION_ALGS,
            &[webpki::anchor_from_trusted_cert(root)?],
            &path[1..],
            UnixTime::now(),
            webpki::KeyUsage::required_if_present(CODE_SIGNING.as_bytes()),
            None,
            None,
        )?;
        let leaf = x509_cert::Certificate::from_der(&path[0])?.tbs_certificate;
        ensure!(
            leaf.subject.to_string()
                == "CN=Microsoft Corporation,O=Microsoft Corporation,L=Redmond,ST=Washington,C=US"
                && leaf
                    .get::<KeyUsage>()?
                    .is_some_and(|(_, usage)| usage.digital_signature())
                && leaf
                    .get::<ExtendedKeyUsage>()?
                    .is_some_and(|(_, usage)| usage.0.contains(&CODE_SIGNING)),
            "expected a Microsoft Corporation code signing certificate"
        );

        // CNG signs the *contents* of signInfo followed by keyInfo, with tabs
        // and CRLF independent of the enclosing document's formatting. See
        // https://github.com/loonghao/msvc-kit/blob/31309a95/src/downloader/manifest_trust.rs
        let message = format!(
            concat!(
                "\t\"signatureMethod\" : \"sha256RSA_cng\",\r\n",
                "\t\"digestMethod\" : \"sha256\",\r\n",
                "\t\"digestValue\" : \"{}\",\r\n",
                "\t\"canonicalization\" : \"\"\r\n",
                "\t\"keyValue\" : {{\r\n",
                "\t\t\t\"rsaKeyValue\" : {{\r\n",
                "\t\t\t\t\t\"modulus\" : \"{}\",\r\n",
                "\t\t\t\t\t\"exponent\" : \"{}\"\r\n",
                "\t\t\t}}\r\n\t}},\r\n",
                "\t\"x509Data\" : [\r\n\t\t\"{}\"\r\n\t]\r\n"
            ),
            info.digest_value,
            rsa.modulus,
            rsa.exponent,
            chain.join("\",\r\n\t\t\"")
        );
        signer.verify_signature(
            webpki::aws_lc_rs::RSA_PKCS1_2048_8192_SHA256,
            message.as_bytes(),
            &STANDARD.decode(&self.signature_value)?,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msvc_sdk::{CHANNEL_URL, Channel};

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
}
