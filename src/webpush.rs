//! Message encryption for Web Push (RFC 8291), the way `UnifiedPush`
//! distributors and the apps' connector expect it: one `aes128gcm` record
//! (RFC 8188) that only the device can open. The push server in between
//! (ntfy.sh, say) sees how long a message is and when it comes, not what
//! it says.
//!
//! The device's keys come with its endpoint (`POST /api/push`): `p256dh`,
//! its P-256 public key, and `auth`, a 16-byte secret shared with this
//! machine only. Each message gets a fresh key pair and salt of its own.
//! The crypto is aws-lc-rs, the one TLS uses (`tls.rs`).

use aws_lc_rs::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{self, ECDH_P256, PrivateKey, UnparsedPublicKey};
use aws_lc_rs::{error::Unspecified, hkdf};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The record size written into the header: the whole message must fit
/// one record, with its delimiter and tag.
const RECORD_SIZE: u32 = 4096;
const TAG: usize = 16;
/// An uncompressed P-256 point: 0x04, x, y.
const POINT: usize = 65;
const AUTH: usize = 16;

/// What a device gave to be written to: its public key and auth secret.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceKeys {
    public: [u8; POINT],
    auth: [u8; AUTH],
}

impl std::fmt::Debug for DeviceKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceKeys(<redacted>)")
    }
}

impl DeviceKeys {
    /// The keys as the connector gives them: unpadded base64url (padding
    /// and the standard alphabet are taken too).
    pub fn parse(p256dh: &str, auth: &str) -> Result<Self, &'static str> {
        let public: [u8; POINT] = decode(p256dh)
            .ok_or("p256dh is no base64")?
            .try_into()
            .map_err(|_| "p256dh is no uncompressed P-256 key")?;
        let auth: [u8; AUTH] = decode(auth)
            .ok_or("auth is no base64")?
            .try_into()
            .map_err(|_| "auth is not 16 bytes")?;
        // A point off the curve is found now, not at the first message.
        agreement::ParsedPublicKey::try_from(UnparsedPublicKey::new(&ECDH_P256, &public))
            .map_err(|_| "p256dh is no P-256 key")?;
        Ok(Self { public, auth })
    }
}

fn decode(text: &str) -> Option<Vec<u8>> {
    let text = text
        .trim()
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_");
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// The `len` bytes HKDF-SHA-256 derives from `ikm` with `salt` and `info`.
fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8]) -> Result<(), Unspecified> {
    struct Len(usize);
    impl hkdf::KeyType for Len {
        fn len(&self) -> usize {
            self.0
        }
    }
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(ikm)
        .expand(&[info], Len(out.len()))?
        .fill(out)
}

/// The content key and nonce of a message (RFC 8291 §3.3, RFC 8188 §2.2,
/// 2.3): from the ECDH secret, bound to both public keys and the device's
/// auth secret, then to the message's salt.
fn content_keys(
    shared: &[u8],
    auth: &[u8],
    device: &[u8],
    sender: &[u8],
    salt: &[u8],
) -> Result<([u8; 16], [u8; 12]), Unspecified> {
    let mut key_info = b"WebPush: info\0".to_vec();
    key_info.extend_from_slice(device);
    key_info.extend_from_slice(sender);
    let mut ikm = [0u8; 32];
    hkdf(auth, shared, &key_info, &mut ikm)?;
    let mut cek = [0u8; 16];
    let mut nonce = [0u8; 12];
    hkdf(salt, &ikm, b"Content-Encoding: aes128gcm\0", &mut cek)?;
    hkdf(salt, &ikm, b"Content-Encoding: nonce\0", &mut nonce)?;
    Ok((cek, nonce))
}

/// `plaintext` encrypted for `to` with a fresh key pair and salt.
pub fn encrypt(to: &DeviceKeys, plaintext: &[u8]) -> anyhow::Result<Vec<u8>> {
    let salt = crate::remote::random_bytes::<16>()?;
    let sender = PrivateKey::generate(&ECDH_P256).map_err(|_| anyhow::anyhow!("no key pair"))?;
    encrypt_with(to, plaintext, &sender, &salt)
}

/// `encrypt`, with the sender's key and salt given: for the RFC's test
/// vector.
fn encrypt_with(
    to: &DeviceKeys,
    plaintext: &[u8],
    sender: &PrivateKey,
    salt: &[u8; 16],
) -> anyhow::Result<Vec<u8>> {
    if plaintext.len() + 1 + TAG > RECORD_SIZE as usize {
        anyhow::bail!(
            "a push message of {} bytes does not fit one record",
            plaintext.len()
        );
    }
    let own = sender
        .compute_public_key()
        .map_err(|_| anyhow::anyhow!("public key"))?;
    let own = own.as_ref();
    let (cek, nonce) = agreement::agree(
        sender,
        UnparsedPublicKey::new(&ECDH_P256, &to.public),
        Unspecified,
        |shared| content_keys(shared, &to.auth, &to.public, own, salt),
    )
    .map_err(|_| anyhow::anyhow!("no shared secret with the device"))?;

    // One record, so the last: the padding delimiter is 2 (RFC 8188 §2).
    let mut record = plaintext.to_vec();
    record.push(2);
    LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).map_err(|_| anyhow::anyhow!("aes key"))?)
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut record,
        )
        .map_err(|_| anyhow::anyhow!("aes-gcm"))?;

    // The header (RFC 8188 §2.1): salt, record size, the sender's public
    // key as key id (RFC 8291 §4).
    let mut message = Vec::with_capacity(16 + 4 + 1 + own.len() + record.len());
    message.extend_from_slice(salt);
    message.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    message.push(u8::try_from(own.len()).expect("65"));
    message.extend_from_slice(own);
    message.extend_from_slice(&record);
    Ok(message)
}

/// The device side, for tests: what `encrypt` sealed, opened with the
/// device's private key and auth secret.
#[cfg(test)]
pub(crate) fn decrypt(device: &PrivateKey, auth: &[u8; AUTH], message: &[u8]) -> Option<Vec<u8>> {
    let salt = message.get(..16)?;
    let id_len = usize::from(*message.get(20)?);
    let sender = message.get(21..21 + id_len)?;
    let mut record = message.get(21 + id_len..)?.to_vec();
    let public = device.compute_public_key().ok()?;
    let (cek, nonce) = agreement::agree(
        device,
        UnparsedPublicKey::new(&ECDH_P256, sender),
        Unspecified,
        |shared| content_keys(shared, auth, public.as_ref(), sender, salt),
    )
    .ok()?;
    let opened = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).ok()?)
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut record,
        )
        .ok()?;
    let (&last, text) = opened.split_last()?;
    (last == 2).then(|| text.to_vec())
}

/// The device of RFC 8291 Appendix A, for tests: public key, auth, private key.
#[cfg(test)]
pub(crate) const TEST_DEVICE: (&str, &str, &str) = (
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
    "BTBZMqHH6r4Tts7J_aSIgg",
    "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94",
);

/// [`TEST_DEVICE`] opening a message, for tests.
#[cfg(test)]
pub(crate) fn open_as_test_device(message: &[u8]) -> Option<Vec<u8>> {
    let device =
        PrivateKey::from_private_key(&ECDH_P256, &URL_SAFE_NO_PAD.decode(TEST_DEVICE.2).ok()?)
            .ok()?;
    let auth: [u8; AUTH] = URL_SAFE_NO_PAD
        .decode(TEST_DEVICE.1)
        .ok()?
        .try_into()
        .ok()?;
    decrypt(&device, &auth, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(text: &str) -> Vec<u8> {
        URL_SAFE_NO_PAD.decode(text).unwrap()
    }

    /// RFC 8291 Appendix A: the example, byte for byte.
    #[test]
    fn the_rfc_8291_example_comes_out_exactly() {
        let device = DeviceKeys::parse(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            "BTBZMqHH6r4Tts7J_aSIgg",
        )
        .unwrap();
        let sender = PrivateKey::from_private_key(
            &ECDH_P256,
            &b64("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"),
        )
        .unwrap();
        assert_eq!(
            sender.compute_public_key().unwrap().as_ref(),
            b64(
                "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
            )
        );
        let salt: [u8; 16] = b64("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let message = encrypt_with(
            &device,
            b"When I grow up, I want to be a watermelon",
            &sender,
            &salt,
        )
        .unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.encode(message),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn each_message_has_its_own_salt_and_key() {
        let device = DeviceKeys::parse(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            "BTBZMqHH6r4Tts7J_aSIgg",
        )
        .unwrap();
        let one = encrypt(&device, b"same").unwrap();
        let two = encrypt(&device, b"same").unwrap();
        assert_eq!(open_as_test_device(&one).unwrap(), b"same");
        assert_eq!(open_as_test_device(&two).unwrap(), b"same");
        // Changed on the way, it does not open.
        let mut bent = one.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert_eq!(open_as_test_device(&bent), None);
        assert_ne!(one[..16], two[..16], "salt");
        assert_ne!(one[21..86], two[21..86], "sender key");
        assert_eq!(one.len(), 16 + 4 + 1 + 65 + 4 + 1 + 16);
    }

    /// The app's test opens this with Tink, the connector's own decryption
    /// (`PushesTest`): the same bytes, both ways.
    #[test]
    fn the_apps_fixture_is_the_notice_encrypted() {
        let fixture = include_str!("../android/app/src/test/resources/push_encrypted.txt");
        let opened = open_as_test_device(&b64(fixture.trim())).expect("opens");
        assert_eq!(
            opened,
            include_bytes!("../mobile/core/src/notice_pushed.json")
        );
    }

    #[test]
    fn keys_that_are_none_are_refused() {
        let point = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
        assert!(DeviceKeys::parse(point, "BTBZMqHH6r4Tts7J_aSIgg==").is_ok());
        assert!(DeviceKeys::parse(point, "BTBZMqHH6r4Tts7J").is_err());
        assert!(DeviceKeys::parse("BAAA", "BTBZMqHH6r4Tts7J_aSIgg").is_err());
        // 65 bytes, but not on the curve.
        let off = format!("BA{}", "A".repeat(85));
        assert!(DeviceKeys::parse(&off, "BTBZMqHH6r4Tts7J_aSIgg").is_err());
        assert!(
            !format!(
                "{:?}",
                DeviceKeys::parse(point, "BTBZMqHH6r4Tts7J_aSIgg").unwrap()
            )
            .contains("BTBZ")
        );
    }
}
