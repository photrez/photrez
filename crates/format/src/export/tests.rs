use super::*;

#[cfg(test)]
mod benchmarks {
    use super::*;

    fn make_rgba(w: u32, h: u32) -> Vec<u8> {
        let mut v = vec![0u8; w as usize * h as usize * 4];
        for (i, b) in v.iter_mut().enumerate() {
            *b = (i * 7) as u8;
        }
        v
    }

    // Measures encode throughput of the existing export path + TIFF (image crate
    // feature "tiff") on a 4K RGBA buffer. Pure CPU; no GPU needed. Answers the export-format cost question:
    // is adding export formats cheap? Run:
    //   cargo test -p photrez-core --release bench_export_formats_4k -- --nocapture
    #[test]
    fn bench_export_formats_4k() {
        let w = 4000u32;
        let h = 3000u32;
        let px = make_rgba(w, h);
        println!(
            "\n[export-bench] W={w} H={h} px={} (4K RGBA, ~{} MB)",
            w as usize * h as usize,
            (w as usize * h as usize * 4) / 1_000_000
        );
        // Existing supported formats via the production export entry point.
        for fmt in ["png", "jpeg", "webp"] {
            let t0 = std::time::Instant::now();
            let out = encode_image(w, h, &px, fmt, 95).expect("encode");
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            println!(
                "  {:<5}: {:7.2} ms  -> {} KB",
                fmt.to_uppercase(),
                ms,
                out.len() / 1024
            );
        }
        // TIFF via image crate directly (feature "tiff") — the candidate new format.
        let t0 = std::time::Instant::now();
        let img = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, px.clone()).unwrap();
        let mut out = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::Tiff,
        )
        .expect("tiff");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("  TIFF : {:7.2} ms  -> {} KB", ms, out.len() / 1024);
    }

    // Incompressible pseudo-random RGBA (Knuth multiplicative hash per byte).
    // Used so the WebP lossless encoder cannot cheat via trivial patterns.
    fn pseudo_noise(w: u32, h: u32) -> Vec<u8> {
        let n = (w as usize) * (h as usize) * 4;
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            let x = (i as u32).wrapping_mul(2654435761).wrapping_add(i as u32);
            v.push((x ^ (x >> 15) ^ (x << 13)) as u8);
        }
        v
    }

    // WebP correctness guard. The `image`/image-webp WebP path is LOSSLESS
    // (VP8L) and ignores `quality`; it is CORRECT (exact round-trip), just large.
    // The earlier "~5 KB WebP = data loss" alarm was a fixture artifact: the
    // `(i*7)` ramp is highly compressible and shrinks to a few KB even losslessly.
    // This guard uses INCOMPRESSIBLE data and asserts the decode equals the
    // original exactly (proving no data loss).
    #[test]
    fn verify_webp_export_valid() {
        let w = 4000u32;
        let h = 3000u32;
        let px = pseudo_noise(w, h);
        let out = encode_image(w, h, &px, "webp", 95).expect("webp encode");
        // Lossless output of incompressible 4K must be large (MBs), not ~5 KB.
        assert!(
            out.len() > 5_000_000,
            "lossless WebP of 4K noise is only {} KB. The encoder is broken.",
            out.len() / 1024
        );
        // Exact round-trip: decode must equal the original pixels.
        let img = image::load_from_memory(&out).expect("decode webp");
        assert_eq!((img.width(), img.height()), (w, h));
        let dec = img.to_rgba8().into_raw();
        assert_eq!(
            dec, px,
            "lossless WebP round-trip mismatch. Real data loss."
        );
    }

    // WebP characterization (image-webp = LOSSLESS-only). Shows the encoder is
    // correct: incompressible 4K -> large file (MBs), and the old "~5 KB defect"
    // was just the compressible ramp fixture. Run:
    //   cargo test -p photrez-core --release bench_webp_lossless -- --nocapture
    #[test]
    fn bench_webp_lossless() {
        let w = 4000u32;
        let h = 3000u32;
        let noise = pseudo_noise(w, h);
        let t0 = std::time::Instant::now();
        let out = encode_image(w, h, &noise, "webp", 95).expect("webp encode");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!(
            "  WEBP[lossless, pseudo-noise 4K]: {:7.2} ms -> {} KB  (large = correct)",
            ms,
            out.len() / 1024
        );
        // A smooth ramp (i*7) — highly compressible,
        // hence the misleading 5 KB. Decode still round-trips exactly.
        let ramp: Vec<u8> = (0..noise.len()).map(|i| (i * 7) as u8).collect();
        let ramp_out = encode_image(w, h, &ramp, "webp", 95).expect("webp encode");
        println!(
            "  WEBP[lossless, ramp 4K]       : {} KB  (small because ramp compresses; NOT data loss)",
            ramp_out.len() / 1024
        );
    }
}

#[cfg(test)]
mod png_decode_tests {
    use super::*;

    fn tiny_png() -> Vec<u8> {
        // Encode a 2x2 (red, green / blue, transparent) PNG via the image crate.
        let img = image::RgbaImage::from_fn(2, 2, |x, y| match (x, y) {
            (0, 0) => image::Rgba([255, 0, 0, 255]),
            (1, 0) => image::Rgba([0, 255, 0, 255]),
            (0, 1) => image::Rgba([0, 0, 255, 255]),
            _ => image::Rgba([0, 0, 0, 0]),
        });
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("encode");
        out.into_inner()
    }

    fn encode_test_rgb(format: image::ImageFormat) -> Vec<u8> {
        let pixels = image::ImageBuffer::<image::Rgb<u8>, _>::from_raw(
            2,
            2,
            vec![21, 47, 89, 21, 47, 89, 21, 47, 89, 21, 47, 89],
        )
        .expect("RGB fixture");
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(pixels)
            .write_to(&mut out, format)
            .expect("encode fixture");
        out.into_inner()
    }

    fn set_png_dimensions(png: &mut [u8], width: u32, height: u32) {
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        let mut crc = !0u32;
        for byte in &png[12..29] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 0 {
                    crc >> 1
                } else {
                    (crc >> 1) ^ 0xedb8_8320
                };
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
    }

    /// A JPEG of `width` x `height` carrying one EXIF orientation tag.
    fn jpeg_with_orientation(width: u32, height: u32, orientation: u16) -> Vec<u8> {
        let image = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x * 40) as u8, (y * 40) as u8, 128])
        });
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut encoded, image::ImageFormat::Jpeg)
            .expect("encode JPEG");
        let jpeg = encoded.into_inner();

        let mut exif = Vec::new();
        exif.extend_from_slice(b"Exif\0\0");
        exif.extend_from_slice(b"II");
        exif.extend_from_slice(&42u16.to_le_bytes());
        exif.extend_from_slice(&8u32.to_le_bytes());
        exif.extend_from_slice(&1u16.to_le_bytes());
        exif.extend_from_slice(&0x0112u16.to_le_bytes());
        exif.extend_from_slice(&3u16.to_le_bytes());
        exif.extend_from_slice(&1u32.to_le_bytes());
        exif.extend_from_slice(&orientation.to_le_bytes());
        exif.extend_from_slice(&0u16.to_le_bytes());
        exif.extend_from_slice(&0u32.to_le_bytes());

        let mut tagged = Vec::with_capacity(jpeg.len() + exif.len() + 4);
        tagged.extend_from_slice(&jpeg[..2]);
        tagged.push(0xFF);
        tagged.push(0xE1);
        tagged.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        tagged.extend_from_slice(&exif);
        tagged.extend_from_slice(&jpeg[2..]);
        tagged
    }

    #[test]
    fn a_truncated_webp_chunk_is_not_trusted_for_orientation() {
        let webp = encode_test_rgb(image::ImageFormat::WebP);
        assert!(
            webp_declared_chunks_fit(&webp),
            "the encoder writes a whole RIFF"
        );
        let mut truncated = webp;
        truncated.extend_from_slice(b"EXIF");
        truncated.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(
            !webp_declared_chunks_fit(&truncated),
            "a declared length past the file is refused"
        );
    }

    #[test]
    fn exif_orientation_reports_and_decodes_the_upright_image() {
        use image::ImageDecoder as _;

        let jpeg = jpeg_with_orientation(3, 2, 6);
        let mut reader =
            image::ImageReader::with_format(Cursor::new(&jpeg), image::ImageFormat::Jpeg);
        reader.no_limits();
        let mut decoder = reader.into_decoder().expect("decoder");
        assert_eq!(
            decoder.orientation().expect("orientation reads"),
            image::metadata::Orientation::Rotate90,
            "the fixture carries EXIF orientation 6"
        );
        let meta = image_dimensions(&jpeg, image::ImageFormat::Jpeg).expect("dimensions");
        assert_eq!(
            (meta.width(), meta.height()),
            (2, 3),
            "orientation 6 turns the stored 3x2 into an upright 2x3"
        );
        let mut destination = vec![0; 2 * 3 * 4];
        let decoded = decode_image_into(&jpeg, image::ImageFormat::Jpeg, &mut destination)
            .expect("decode the rotated portrait past its limits");
        assert_eq!((decoded.width(), decoded.height()), (2, 3));
    }

    #[test]
    fn dimensions_probe_matches() {
        let meta = png_dimensions(&tiny_png()).expect("dims");
        assert_eq!(meta.width(), 2);
        assert_eq!(meta.height(), 2);
    }

    #[test]
    fn decode_into_buffer_pixel_exact() {
        let mut buf = vec![0u8; 2 * 2 * 4];
        let meta = decode_png_into(&tiny_png(), &mut buf).expect("decode");
        assert_eq!((meta.width(), meta.height()), (2, 2));
        assert_eq!(
            &buf,
            &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0]
        );
    }

    #[test]
    fn rejects_truncated_and_undersized_buffer() {
        assert!(png_dimensions(b"not a png").is_err());
        let mut small = vec![0u8; 4]; // too small on purpose
        assert!(decode_png_into(&tiny_png(), &mut small).is_err());
    }

    #[test]
    fn undersized_buffer_is_rejected_from_ihdr_before_body_decode() {
        let png = tiny_png();
        let ihdr_end = 8 + 4 + 4 + 13 + 4;
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");

        let truncated_png = png[..ihdr_end].to_vec();
        let mut destination = vec![0xA5; 15];
        let result = decode_png_into(&truncated_png, &mut destination);

        assert_eq!(result.err().as_deref(), Some("buffer too small: 15 < 16"));
        assert_eq!(destination, vec![0xA5; 15]);
    }

    #[test]
    fn overflowing_ihdr_rgba_size_returns_error_without_panic() {
        let mut png = tiny_png();
        set_png_dimensions(&mut png, u32::MAX, u32::MAX);

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decode_png_into(&png, &mut [])
        }));
        assert!(matches!(result, Ok(Err(ref error)) if error == "PNG dimensions too large"));
    }

    #[test]
    fn bounded_decode_png_pixels_are_exact() {
        let mut dst = vec![0; 2 * 2 * 4];
        let meta =
            decode_image_into(&tiny_png(), image::ImageFormat::Png, &mut dst).expect("decode PNG");

        assert_eq!((meta.width(), meta.height()), (2, 2));
        assert_eq!(
            dst,
            [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0]
        );
    }

    #[test]
    fn bounded_decode_dispatches_enabled_formats() {
        for format in [
            image::ImageFormat::Jpeg,
            image::ImageFormat::WebP,
            image::ImageFormat::Gif,
            image::ImageFormat::Bmp,
            image::ImageFormat::Tiff,
        ] {
            let encoded = encode_test_rgb(format);
            let mut dst = vec![0; 2 * 2 * 4];
            let meta = decode_image_into(&encoded, format, &mut dst)
                .unwrap_or_else(|error| panic!("{format:?} decode failed: {error}"));
            assert_eq!((meta.width(), meta.height()), (2, 2), "{format:?}");
        }
    }

    #[test]
    fn bounded_decode_rejects_small_destination_before_body_decode() {
        let png = tiny_png();
        let header_only = &png[..33];
        let mut dst = vec![0xA5; 15];

        let result = decode_image_into(header_only, image::ImageFormat::Png, &mut dst);

        assert_eq!(result.err().as_deref(), Some("buffer too small: 15 < 16"));
        assert_eq!(dst, vec![0xA5; 15]);
    }

    #[test]
    fn bounded_decode_rejects_truncated_input() {
        let png = tiny_png();
        let mut dst = vec![0; 2 * 2 * 4];

        assert!(decode_image_into(&png[..33], image::ImageFormat::Png, &mut dst).is_err());
    }

    #[test]
    fn bounded_decode_rejects_unsupported_format() {
        let error = match decode_image_into(b"not an image", image::ImageFormat::Pnm, &mut []) {
            Err(error) => error,
            Ok(_) => panic!("PNM is not an enabled import format"),
        };

        assert!(error.contains("Unsupported"));
    }

    #[test]
    fn bounded_decode_rejects_overflowing_dimensions_without_panicking() {
        let mut png = tiny_png();
        set_png_dimensions(&mut png, u32::MAX, u32::MAX);

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decode_image_into(&png, image::ImageFormat::Png, &mut [])
        }));

        assert!(matches!(result, Ok(Err(_))));
    }

    fn zlib_zeros(repeats_258: usize) -> Vec<u8> {
        let mut out = vec![0x78u8, 0x01u8];
        let mut bit_buf: u32 = 0;
        let mut bit_len: u32 = 0;
        let mut push_bits = |bits: u32, count: u32| {
            bit_buf |= bits << bit_len;
            bit_len += count;
            while bit_len >= 8 {
                out.push((bit_buf & 0xff) as u8);
                bit_buf >>= 8;
                bit_len -= 8;
            }
        };
        fn reverse_bits(code: u16, count: u32) -> u32 {
            let mut rev = 0u32;
            for i in 0..count {
                if (code >> (count - 1 - i)) & 1 != 0 {
                    rev |= 1 << i;
                }
            }
            rev
        }
        // Fixed-Huffman DEFLATE block: 1 zero literal + repeats_258 * (len 258, dist 1).
        push_bits(0b011, 3);
        push_bits(reverse_bits(0b0011_0000, 8), 8);
        for _ in 0..repeats_258 {
            push_bits(reverse_bits(0b1100_0101, 8), 8);
            push_bits(0, 5);
        }
        push_bits(reverse_bits(0b000_0000, 7), 7);
        if bit_len > 0 {
            out.push((bit_buf & 0xff) as u8);
        }
        let total = 1 + repeats_258 * 258;
        let adler = (((total % 65_521) as u32) << 16) | 1;
        out.extend_from_slice(&adler.to_be_bytes());
        out
    }

    fn png_chunk(chunk_type: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = Vec::with_capacity(12 + data.len());
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(chunk_type);
        chunk.extend_from_slice(data);
        let mut crc = !0u32;
        for byte in &chunk[4..] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 0 {
                    crc >> 1
                } else {
                    (crc >> 1) ^ 0xedb8_8320
                };
            }
        }
        chunk.extend_from_slice(&(!crc).to_be_bytes());
        chunk
    }

    #[test]
    fn png_dimensions_and_decode_png_into_bound_compressed_ztxt_ancillary_chunk() {
        let base = tiny_png();
        let mut ztxt_data = b"Comment\0\0".to_vec();
        ztxt_data.extend_from_slice(&zlib_zeros(1000));
        let ztxt = png_chunk(b"zTXt", &ztxt_data);
        let mut png = Vec::with_capacity(base.len() + ztxt.len());
        png.extend_from_slice(&base[..33]);
        png.extend_from_slice(&ztxt);
        png.extend_from_slice(&base[33..]);

        // Header probe reads IHDR directly without decompressing zTXt.
        let meta = png_dimensions(&png).expect("IHDR dimensions probe succeeds");
        assert_eq!((meta.width(), meta.height()), (2, 2));

        // Bounded 4x input headroom handles png 0.18 chunk-buffer accounting without decompressing zTXt.
        let mut dst = vec![0u8; 2 * 2 * 4];
        let decoded = decode_png_into(&png, &mut dst)
            .expect("compressed zTXt within 4x input budget should not fail chunk accounting");
        assert_eq!((decoded.width(), decoded.height()), (2, 2));
    }

    #[test]
    fn png_decode_max_alloc_allows_one_gib_layer_above_image_default_512mib() {
        const ONE_GIB: usize = 1_073_741_824;
        const FIVE_TWELVE_MIB: u64 = 512 * 1024 * 1024;
        let max_alloc = png_decode_max_alloc(ONE_GIB, 1_048_576).expect("1 GiB budget fits");
        assert!(max_alloc > FIVE_TWELVE_MIB);
        assert_eq!(max_alloc, (ONE_GIB + 4 * 1_048_576) as u64);
        assert!(png_decode_max_alloc(usize::MAX, 1).is_err());
    }

    #[test]
    fn decode_png_into_decodes_solid_8192x8192_png() {
        let w = 8192u32;
        let h = 8192u32;
        let src = vec![0u8; w as usize * h as usize * 4];
        let png = encode_image(w, h, &src, "png", 95).expect("encode 8K solid PNG");
        assert!(
            png.len() < 4_000_000,
            "solid 8K PNG should compress tightly, got {} bytes",
            png.len()
        );
        let mut dst = vec![0u8; src.len()];
        let meta = decode_png_into(&png, &mut dst).expect("solid 8K PNG must decode cleanly");
        assert_eq!((meta.width(), meta.height()), (w, h));
    }
}
