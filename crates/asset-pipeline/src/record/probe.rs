//! What the linked libraries do, tried on small samples: the other half of
//! the pipeline's version. The lock file ([`super::lock`]) tells a library's
//! version, not the options it was compiled with: those are the program's,
//! and two programs of one workspace differ in them (xtask's `image` reads
//! TGA, the game's doesn't). An option that changes no baked byte must not
//! drop the record and one that does must, so the bytes themselves decide.
//!
//! The samples cover the libraries that turn a master into other bytes:
//! PNG and JPEG textures through the glTF importer, Vorbis both ways, the
//! BC blocks and, for a Web bake, Basis Universal.

use crate::manifest::Platform;
use crate::texture::ktx2::{self, Ktx2Mode};

const JPEG: &[u8] = include_bytes!("probe.jpg");

/// Everything the samples became, one after the other. An error is an
/// answer too: a program that can't read a sample is told from one that can.
pub(super) fn bytes(platform: Platform) -> Vec<u8> {
    let mut out = Vec::new();
    let mut eat = |name: &str, bytes: &[u8]| {
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(bytes);
    };
    let (w, h) = (16u32, 16u32);
    let rgba: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [x * 16, y * 16, (x * 37) ^ (y * 11), 255 - x * y].map(|v| v as u8)
        })
        .collect();

    for (mime, file) in [
        ("image/jpeg", JPEG.to_vec()),
        ("image/png", png(w, h, &rgba)),
    ] {
        match image(mime, &file) {
            Ok(pixels) => eat(mime, &pixels),
            Err(e) => eat(mime, e.as_bytes()),
        }
    }

    let tone: Vec<f32> = (0..2048)
        .map(|i| ((i * i) % 4001) as f32 / 4001.0 - 0.5)
        .collect();
    match crate::audio::vorbis::encode(&tone, 22050, 5.0, 1) {
        Ok(ogg) => {
            eat("vorbis", &ogg);
            match crate::audio::vorbis::decode(&ogg) {
                Ok((_, s)) => eat(
                    "vorbis decoded",
                    &s.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
                ),
                Err(e) => eat("vorbis decoded", e.as_bytes()),
            }
        }
        Err(e) => eat("vorbis", e.as_bytes()),
    }

    for f in [
        crate::BcFormat::Bc1,
        crate::BcFormat::Bc3,
        crate::BcFormat::Bc4,
        crate::BcFormat::Bc5,
        crate::BcFormat::Bc7,
    ] {
        eat("bc", &f.encode(w, h, &rgba));
        eat("bc decoded", &f.preview(w, h, &rgba));
    }
    let numbers = crate::BcFormat::Bc7.encode_numbers(w, h, &rgba);
    eat("bc numbers", &numbers);

    if platform == Platform::Web {
        for mode in [Ktx2Mode::Etc1s, Ktx2Mode::Uastc] {
            match ktx2::encode_cached(mode, w, h, &rgba) {
                Ok(e) => {
                    eat(mode.name(), &e.ktx2);
                    eat("decoded", &e.decoded);
                }
                Err(e) => eat(mode.name(), e.as_bytes()),
            }
        }
        // A data map's, which the encoder weighs another way.
        let mean = trino_core::mip::MipAlpha::Linear;
        match ktx2::encode_mipmapped(Ktx2Mode::Uastc, w, h, &rgba, mean) {
            Ok(e) => eat("linear", &e.ktx2),
            Err(e) => eat("linear", e.as_bytes()),
        }
    }
    out
}

fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    let written = e.write_header().and_then(|mut w| w.write_image_data(rgba));
    if let Err(e) = written {
        return e.to_string().into_bytes();
    }
    out
}

/// The pixels the glTF importer reads from `file`, embedded as models embed
/// their textures.
fn image(mime: &str, file: &[u8]) -> Result<Vec<u8>, String> {
    let mut bin = file.to_vec();
    bin.resize(bin.len().next_multiple_of(4), 0);
    let mut json = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{0}}}],"bufferViews":[{{"buffer":0,"byteLength":{1}}}],"images":[{{"bufferView":0,"mimeType":"{mime}"}}]}}"#,
        bin.len(),
        file.len()
    )
    .into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut glb = b"glTF\x02\0\0\0".to_vec();
    glb.extend(((12 + 8 + json.len() + 8 + bin.len()) as u32).to_le_bytes());
    for (kind, chunk) in [(b"JSON", &json), (b"BIN\0", &bin)] {
        glb.extend((chunk.len() as u32).to_le_bytes());
        glb.extend(kind);
        glb.extend(chunk);
    }
    let (_, _, images) = gltf::import_slice(&glb).map_err(|e| e.to_string())?;
    let image = images.into_iter().next().ok_or("no image")?;
    Ok(image.pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sample no library can read would stand for nothing.
    #[test]
    fn every_sample_is_read_and_the_answer_is_stable() {
        let jpeg = image("image/jpeg", JPEG).unwrap();
        assert_eq!(jpeg.len(), 24 * 16 * 3);
        let rgba = vec![9; 8 * 8 * 4];
        assert_eq!(image("image/png", &png(8, 8, &rgba)).unwrap(), rgba);
        assert!(image("image/x-tga", &rgba).is_err());
        let web = bytes(Platform::Web);
        assert_eq!(web, bytes(Platform::Web));
        let pc = bytes(Platform::Pc);
        assert!(web.starts_with(&pc) && web.len() > pc.len() + 1000);
    }
}
