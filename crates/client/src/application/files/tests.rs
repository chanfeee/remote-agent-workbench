use super::*;

const PNG_HEADER: &[u8] = b"\x89PNG\r\n\x1a\n";

#[test]
fn attachment_image_magic_supplies_the_extension() -> Result<()> {
    for (bytes, extension) in [
        (PNG_HEADER, "png"),
        (b"\xff\xd8\xff\xe0", "jpg"),
        (b"RIFF\x00\x00\x00\x00WEBP", "webp"),
        (b"GIF87a", "gif"),
        (b"GIF89a", "gif"),
    ] {
        assert_eq!(validate_attachment_image(bytes)?, extension);
    }
    for bytes in [
        b"".as_slice(),
        b"fake.png",
        b"<svg/>",
        b"RIFF\0\0\0\0WAVE",
        b"GIF89",
    ] {
        assert!(matches!(
            validate_attachment_image(bytes),
            Err(ClientError::Argument(
                "Choose a PNG, JPEG, WebP, or GIF image."
            ))
        ));
    }
    Ok(())
}

#[test]
fn attachment_validation_accepts_a_header_and_checks_total_size() -> Result<()> {
    assert_eq!(
        validate_attachment_image_header(PNG_HEADER, MAX_ATTACHMENT_BYTES as u64)?,
        "png"
    );
    assert!(matches!(
        validate_attachment_image_header(PNG_HEADER, MAX_ATTACHMENT_BYTES as u64 + 1),
        Err(ClientError::Argument("Images must be 4 MiB or smaller."))
    ));
    let mut oversized = PNG_HEADER.to_vec();
    oversized.resize(MAX_ATTACHMENT_BYTES + 1, 0);
    assert!(matches!(
        validate_attachment_image(&oversized),
        Err(ClientError::Argument("Images must be 4 MiB or smaller."))
    ));
    Ok(())
}

#[test]
fn attachment_filename_stem_is_sanitized_and_limited() {
    assert_eq!(attachment_stem("../A B-é.png"), "___A_B-_");
    assert_eq!(attachment_stem("no-extension"), "no-extension");
    assert_eq!(
        attachment_stem(&format!("{}.gif", "a".repeat(100))),
        "a".repeat(80)
    );
}
