# Native test fixtures

These files are used only by the `native` conversion tests to verify OGG, Opus, and M4A decoding, audio extraction from MP4 and WebM videos, a VP9 + Opus WebM → MP4 → WebM remux round trip, H.264/AAC fixtures for MP4 remux and for the H.264→WebM and H.264→GIF re-encodes, and font container conversions for TrueType (glyf) and OpenType (CFF) fonts, plus AVIF and HEIC decoding, PDF page rasterisation of a
document Chrome wrote, and RAR and 7z reading for the comic re-pack path.
- `piano.ogg` — Ogg Vorbis, CC0 1.0. Source: [`themankindproject/audiofp`](https://github.com/themankindproject/audiofp/blob/main/tests/assets/piano.ogg); its [`CREDITS.md`](https://github.com/themankindproject/audiofp/blob/main/tests/assets/CREDITS.md) marks it CC0 and generated for that project.
- `sample.m4a` — AAC in an audio-only M4A, 22 KB. Remuxed from the audio track of WPT's [`media/A4.mp4`](https://github.com/web-platform-tests/wpt/blob/master/media/A4.mp4) with the video track removed and the `esds` SLConfigDescriptor set to the MP4 predefined value. WPT is licensed under the [3-Clause BSD License](https://github.com/web-platform-tests/wpt/blob/master/LICENSE.md).
- `sample-video.mp4` — H.264 video with an AAC audio track, 53 KB. Copied from WPT's [`media/A4.mp4`](https://github.com/web-platform-tests/wpt/blob/master/media/A4.mp4). WPT is licensed under the [3-Clause BSD License](https://github.com/web-platform-tests/wpt/blob/master/LICENSE.md).
- `sample-odd-h264.mp4` — 321×241 H.264 High 4:4:4 Predictive (`yuv444p`) with one 48 kHz mono AAC track, 1 s. Generated with FFmpeg 9.1 (libx264 and the native AAC encoder) from FFmpeg's own `color` and `sine` sources, so it contains no third-party media. This is the odd-dimension MP4 remux fixture, and its 321x241 size is what the encode path's even-dimension scale filter exists for: yuv420p cannot hold an odd width or height, so a re-encode without the filter fails outright. Tests must not need libx264 because the file is committed:

  ```sh
  ffmpeg -y -f lavfi -i color=c=black:s=321x241:r=30:d=1 \
    -f lavfi -i sine=frequency=440:sample_rate=48000:duration=1 \
    -c:v libx264 -pix_fmt yuv444p -profile:v high444 -crf 18 \
    -c:a aac -b:a 96k -ac 1 -shortest sample-odd-h264.mp4
  ```
- `sample-even-h264.mp4` — 320×240 H.264 High (`yuv420p`) with one 48 kHz mono AAC track, 1 s. The even-dimension counterpart, generated with the same FFmpeg 9.1 sources and encoder settings as the odd fixture; used for the H.264→WebM re-encode test and as the source the GIF argument test encodes:

  ```sh
  ffmpeg -y -f lavfi -i color=c=black:s=320x240:r=30:d=1 \
    -f lavfi -i sine=frequency=440:sample_rate=48000:duration=1 \
    -c:v libx264 -pix_fmt yuv420p -profile:v high -crf 18 \
    -c:a aac -b:a 96k -ac 1 -shortest sample-even-h264.mp4
  ```
- `sample-multitrack-h264.mp4` — two copied H.264 video tracks plus the AAC track from `sample-even-h264.mp4`. Used to prove that an MP4 with more than one video track is re-encoded rather than stream-copied:

  ```sh
  ffmpeg -y -i sample-even-h264.mp4 -map 0:v:0 -map 0:v:0 -map 0:a:0 \
    -c copy sample-multitrack-h264.mp4
  ```
- The AVI the real-ffmpeg encode test needs is not committed: the test writes
  one with ffmpeg's own `testsrc2` and `sine` sources, MPEG-4 Part 2 video with
  PCM audio (both encoders are built into every ffmpeg, so no external library
  is involved). Neither stream may be copied into MP4, which is what makes it
  the re-encode fixture:

  ```sh
  ffmpeg -y -f lavfi -i testsrc2=size=320x240:rate=10:duration=1 \
    -f lavfi -i sine=frequency=440:duration=1 \
    -c:v mpeg4 -q:v 5 -c:a pcm_s16le -shortest synthetic.avi
  ```
- `sample-opus.webm` — VP9 video with an Opus audio track, 99 KB. Copied from Chromium's [`media/test/data/bear-vp9-opus.webm`](https://github.com/chromium/chromium/blob/main/media/test/data/bear-vp9-opus.webm). Chromium is licensed under the [3-Clause BSD License](https://chromium.googlesource.com/chromium/src/+/main/LICENSE).
- `sample-opus.mp4` — AV1 video with an Opus audio track, 49 KB. Copied from Chromium's [`media/test/data/bear-av1-opus.mp4`](https://github.com/chromium/chromium/blob/main/media/test/data/bear-av1-opus.mp4). Chromium is licensed under the [3-Clause BSD License](https://chromium.googlesource.com/chromium/src/+/main/LICENSE).
- `sample-vp9-opus.webm`, `sample-vp9-opus.mp4`, and `sample-vp9-opus-roundtrip.webm` — 2 s of generated 320×240 VP9 video and a 440 Hz Opus sine tone, remuxed WebM → MP4 → WebM without re-encoding. Generated with FFmpeg 9.1 (libvpx 1.17.0, libopus) from FFmpeg's own `testsrc2` and `sine` sources, so they contain no third-party media:

  ```sh
  ffmpeg -f lavfi -i testsrc2=size=320x240:rate=30:duration=2 \
    -f lavfi -i sine=frequency=440:sample_rate=48000:duration=2 \
    -c:v libvpx-vp9 -b:v 300k -pix_fmt yuv420p \
    -c:a libopus -b:a 96k -shortest sample-vp9-opus.webm
  ffmpeg -i sample-vp9-opus.webm -c copy sample-vp9-opus.mp4
  ffmpeg -i sample-vp9-opus.mp4 -c copy sample-vp9-opus-roundtrip.webm
  ```
- `sample-two-opus-tracks.webm` — two 48 kHz mono Opus tracks (1 s and 1.01 s) whose final blocks carry different Matroska DiscardPadding values (13.5 ms and 3.5 ms). Generated with FFmpeg 9.1 (libopus) from its own `sine` source:

  ```sh
  ffmpeg -f lavfi -i sine=frequency=440:duration=1 \
    -f lavfi -i sine=frequency=880:duration=1.01 \
    -map 0:a -map 1:a -c:a libopus -b:a 96k -ar 48000 -ac 1 \
    sample-two-opus-tracks.webm
  ```
- `sample-aac.m4a` — 2 s of 440 Hz mono AAC-LC at 44.1 kHz with an MP4 edit list (1024-sample priming, 88,200-sample duration). Used to verify that the edit list trims AAC priming and padding. Generated with FFmpeg 9.1's native AAC encoder:

  ```sh
  ffmpeg -f lavfi -i sine=frequency=440:sample_rate=44100:duration=2 \
    -c:a aac -b:a 128k sample-aac.m4a
  ```
- `sample-aac-51.m4a` — 2 s of 440 Hz AAC-LC in 5.1 at 48 kHz. The track is listed with six channels; Symphonia's AAC decoder only handles up to stereo, so this fixture also verifies the clear multichannel-AAC error:

  ```sh
  ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000:duration=2 \
    -af "pan=5.1|FL=c0|FR=c0|FC=c0|LFE=c0|BL=c0|BR=c0" \
    -c:a aac -b:a 384k sample-aac-51.m4a
  ```
- `sample-ac3.ac3`, `sample-ac3.mkv`, and `sample-ac3.mp4` — the same 2 s of 440 Hz AC-3 in 5.1 at 48 kHz, as an elementary stream, in Matroska, and in MP4. The three containers exercise the raw syncframe walker and the packet paths:

  ```sh
  ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000:duration=2 \
    -af "pan=5.1|FL=c0|FR=c0|FC=c0|LFE=c0|BL=c0|BR=c0" \
    -c:a ac3 -b:a 384k sample-ac3.ac3
  ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000:duration=2 \
    -af "pan=5.1|FL=c0|FR=c0|FC=c0|LFE=c0|BL=c0|BR=c0" \
    -c:a ac3 -b:a 384k sample-ac3.mkv
  ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000:duration=2 \
    -af "pan=5.1|FL=c0|FR=c0|FC=c0|LFE=c0|BL=c0|BR=c0" \
    -c:a ac3 -b:a 384k sample-ac3.mp4
  ```
- `sample-eac3.mkv` — 2 s of 440 Hz E-AC-3 in 5.1 at 48 kHz:

  ```sh
  ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000:duration=2 \
    -af "pan=5.1|FL=c0|FR=c0|FC=c0|LFE=c0|BL=c0|BR=c0" \
    -c:a eac3 -b:a 384k sample-eac3.mkv
  ```
- `sample-ac3-center.ac3` — 2 s of 440 Hz AC-3 in 5.1 with audio only in the centre channel. A stereo downmix that keeps just the first two channels would be silent, so this fixture proves the standard centre/surround coefficients are applied:

  ```sh
  ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000:duration=2 \
    -af "pan=5.1|FC=c0" -c:a ac3 -b:a 192k sample-ac3-center.ac3
  ```
- `sample.mod` — a 2140-byte ProTracker MOD generated for this project: one 4-channel pattern, a single 32-byte looped sine sample played at C-2 with speed 1, about 1.38 s of audible tone. It is the module-music fixture for the ffmpeg libopenmpt route, with no third-party content.
- `abel-regular.ttf` — Abel Regular, 35 KB, TrueType (`glyf`) outlines. Used as the main font fixture: every container conversion is round-tripped and the result is rendered back with `resvg`, comparing ink against the source font. Copied from Google Fonts' [`ofl/abel/Abel-Regular.ttf`](https://github.com/google/fonts/blob/main/ofl/abel/Abel-Regular.ttf), which is licensed under the [SIL Open Font License 1.1](https://github.com/google/fonts/blob/main/ofl/abel/OFL.txt):
- `source-code-pro-regular.otf` — Source Code Pro Regular, 128 KB, CFF (`OTTO`) outlines. The CFF counterpart of the fixture above, so both sfnt flavours are exercised. Copied from Adobe's [`adobe-fonts/source-code-pro`](https://github.com/adobe-fonts/source-code-pro/blob/release/OTF/SourceCodePro-Regular.otf), licensed under the [SIL Open Font License 1.1](https://github.com/adobe-fonts/source-code-pro/blob/release/LICENSE.md):
- `abel-regular.woff2` — 9 KB, Abel's latin subset exactly as Google Fonts serves it, including the WOFF2 `glyf`/`loca` transform. This is the only fixture whose glyph data has been pre-compressed by someone else's encoder, so it proves the decoder reverses the transform rather than only reading files this crate wrote. Downloaded from the `src` URL in the Google Fonts CSS response for `family=Abel`; same SIL Open Font License 1.1 as the TTF. It is a subset, so its cmap covers U+0000-00FF, not the full character set of `abel-regular.ttf`.

  ```sh
  curl -L -o abel-regular.ttf https://raw.githubusercontent.com/google/fonts/main/ofl/abel/Abel-Regular.ttf
  curl -L -o source-code-pro-regular.otf https://raw.githubusercontent.com/adobe-fonts/source-code-pro/release/OTF/SourceCodePro-Regular.otf
  curl -L -o abel-regular.woff2 https://fonts.gstatic.com/s/abel/v18/MwQ5bhbm2POE2V9BPQ.woff2
  ```
- `sample-avif-quad.avif` — a 64×64 AVIF still image: four solid 32×32 quadrants (red, green, blue, white), encoded losslessly at 8-bit 4:4:4. This is the known-content fixture: the test decodes it and compares each quadrant against the source colour within a tolerance of 3 per channel. FFmpeg's `color` source writes those quadrants as 253/0/0, 0/254/0, 0/0/254 and 255/255/255, so the expected values are those and not pure 255. Generated with FFmpeg 9.1 (libaom-av1) from FFmpeg's own sources, so it contains no third-party media:

  ```sh
  ffmpeg -y -f lavfi -i color=c=0xFF0000:s=32x32:d=1 \
    -f lavfi -i color=c=0x00FF00:s=32x32:d=1 \
    -f lavfi -i color=c=0x0000FF:s=32x32:d=1 \
    -f lavfi -i color=c=0xFFFFFF:s=32x32:d=1 \
    -filter_complex "[0][1]hstack[t];[2][3]hstack[b];[t][b]vstack" \
    -frames:v 1 -update 1 quad.png
  ffmpeg -y -i quad.png -c:v libaom-av1 -still-picture 1 \
    -aom-params lossless=1 -pix_fmt yuv444p -f avif sample-avif-quad.avif
  ```
- `sample-avif-quad-10bit.avif` — the same four quadrants coded at 10-bit 4:4:4, 368 bytes. It exercises the high-bit-depth decode path: the decoder produces a 16-bit image, and the test compares the quadrants against the same expected colours within the same tolerance:

  ```sh
  ffmpeg -y -i quad.png -c:v libaom-av1 -still-picture 1 \
    -aom-params lossless=1 -pix_fmt yuv444p10le -f avif sample-avif-quad-10bit.avif
  ```
- `sample-avif-alpha-irot.avif` — a 256×256 image of black letters on a translucent white background with an `irot` quarter turn and an alpha auxiliary image item carrying the translucency, 10 KB. Decodes to 256×512 with partial alpha, so it covers the `auxC` alpha merge and the transformative properties. Copied from libavif's [`tests/data/abc_color_irot_alpha_irot.avif`](https://github.com/AOMediaCodec/libavif/blob/main/tests/data/abc_color_irot_alpha_irot.avif), whose [`tests/data/README.md`](https://github.com/AOMediaCodec/libavif/blob/main/tests/data/README.md) licenses it "same as libavif", the [2-Clause BSD License](https://github.com/AOMediaCodec/libavif/blob/main/LICENSE).
- `sample-avif-grid.avif` — an 80×80 image stored as a 2×2 `grid` of 40×40 tiles with a non-grid alpha item, 2.4 KB. Covers grid derivation and tile assembly. Copied from libavif's [`tests/data/color_grid_alpha_nogrid.avif`](https://github.com/AOMediaCodec/libavif/blob/main/tests/data/color_grid_alpha_nogrid.avif), licensed "same as libavif" (2-Clause BSD).
- `sample-avif-sequence.avif` — a 150×150 still plus a 5-frame image sequence track (the `avis` brand, 1/30 s per frame, play once), 1.2 KB. The still path presents the primary still; the animated path decodes the track's five frames, their 1/30 s delays and the play-once loop count. Copied from libavif's [`tests/data/colors-animated-8bpc.avif`](https://github.com/AOMediaCodec/libavif/blob/main/tests/data/colors-animated-8bpc.avif), licensed "same as libavif" (2-Clause BSD).
- `sample-animated.avif` — a 64×64 animated AVIF image: three solid frames (red, green, blue) with durations 100 ms, 200 ms and 300 ms and a loop count of 3, 1.1 KB. Written by this app's own AVIF sequence encoder from `sample-animated.jxl` and verified with `avifdec --info` (libavif 0.11.1) and FFmpeg, which report three frames with those durations; the test decodes it and checks every frame, delay and the loop count.
- `sample-heic-photo.heic` — the reference real-world HEIC: a 1280×854 HEVC photo with no alpha and no EXIF orientation, 701 KB. The test decodes it and compares three sampled pixels against FFmpeg 9.1's decode of the same file (tolerance 8 per channel, which is colour-conversion rounding), and asserts every pixel is opaque because the file has no alpha channel. Copied from libheif's [`examples/example.heic`](https://github.com/strukturag/libheif/blob/master/examples/example.heic); that directory carries its own [`examples/COPYING`](https://github.com/strukturag/libheif/blob/master/examples/COPYING), the MIT licence, which is why this file is not under libheif's LGPL.
- `sample-heic-alpha-orientation.heic` — a 64×32 HEIC: the left half opaque red, the right half green at alpha 128, with EXIF orientation 6, 738 bytes. Decoding it must produce a 32×64 image with the red half on top and the green half (alpha 128) at the bottom, which is what covers the alpha auxiliary item and the EXIF rotation in one fixture. Generated from that known content with `heifer` 0.5.1's own encoder (`heifer` and `heifer-hevc-enc` are MIT OR Apache-2.0), then the two bytes of the orientation tag were set to 6, because the encoder writes orientation 1 for pixels that are already upright. There is no FFmpeg route to a HEIC file: FFmpeg 9.1 has no HEIF muxer and its AVIF muxer refuses an HEVC codestream:

  ```sh
  # heifer's encoder writes the container and the HEVC codestream; the source is
  # built in memory as described above, then the orientation SHORT is set to 6.
  # The committed bytes are what the tests read, so no encoder is needed to run them.
  ```
- `sample-jxl.jxl` — a 64×64 lossless JPEG XL still image: four solid 32×32 quadrants (red, green, blue, white), 60 bytes. Generated with `cjxl` 0.7.0 from a PNG drawn with ImageMagick, so it is an independent encoder's output rather than this app's own:
- `sample-animated.jxl` — a 64×64 animated JPEG XL image: three solid frames (red, green, blue) with durations 100 ms, 200 ms and 300 ms and a loop count of 3, 91 bytes. Generated with `jxl-encoder` 0.4.1 as a one-off fixture generator (it is AGPL-3.0-only or commercial, so it is **not** a dependency of this app; only its output is committed). The test decodes it with `jxl-oxide` and checks every frame, delay and the loop count:
- `sample.jng` — a 64×64 JNG: four solid 32×32 quadrants (red, green, blue, white), 409 bytes. Generated with ImageMagick 6.9.11 from a PNG drawn with ImageMagick, so it is an independent encoder's output; the JPEG is lossy, so the test compares each quadrant within a tolerance of 4.
- `sample-alpha.jng` — a 16×16 JNG with a translucent red square on a transparent background, 523 bytes, with the alpha mask in PNG-style `IDAT` chunks. Generated with ImageMagick 6.9.11; the test checks the exact alpha values and the reddish centre.
- `sample-jdaa.jng` — the same 16×16 alpha image with the alpha mask stored as a JPEG grayscale `JDAA` datastream (`alpha_compression_method` 8), 800 bytes. Built from `sample-alpha.jng` by replacing its `IDAT` chunks with a JPEG of the extracted alpha channel and setting the JHDR alpha compression byte to 8; the test checks the alpha is near 128 and the centre is reddish.
- `sample-gray.jng` — a 16×16 grayscale JNG (`color_type` 8) with a black-to-white vertical gradient, 252 bytes. Generated with ImageMagick 6.9.11; the test checks the top is dark, the bottom is bright and the channels are equal.
- `sample-chrome.pdf` — a one-page A4 PDF written by Chrome 158's own PDF
  backend from `pdf-source.html`, 55 KB. The page carries Abel text in two
  sizes, an inline SVG with five coloured shapes, and a bordered table, so the
  rasteriser is exercised on a document that no code in this crate produced: the
  app's own text writer embeds no font and draws no vector art. Abel is embedded
  as a subset (`FontFile2`, CID-keyed TrueType), and Source Code Pro, the
  monospace line, arrives as a `Type3` font whose glyphs are content streams,
  so the fixture covers both a font program and outlined glyphs. The test renders
  it at one pixel per point and asserts the 594 x 841 page size (A4 is
  594.96 x 841.92 points, floored as the web handler floors it), an opaque alpha
  channel on every pixel, ink on more than 5% of the page, at least 100 pixels of
  the accent red `#b3261e` from the source, and more than 50 distinct colours,
  which is what anti-aliased glyph and vector edges produce and a page of filled
  boxes would not. Printed from the committed HTML with:

  ```sh
  chrome --headless=new --disable-gpu --no-sandbox --no-pdf-header-footer \
    --virtual-time-budget=10000 --user-data-dir=/tmp/chrome-print \
    --print-to-pdf=sample-chrome.pdf pdf-source.html
  ```

  Re-printing reproduces the page but not the bytes, because Chrome stamps a
  creation date and a document ID into the file. The text and the vector art are
  this repository's own, the embedded subset is the SIL Open Font License 1.1
  Abel already in this directory, and the writer is Chrome's, so the file carries
  no third-party content of its own.
- `pdf-source.html` — the page `sample-chrome.pdf` is printed from, kept so the
  fixture can be regenerated. It loads `abel-regular.ttf` and
  `source-code-pro-regular.otf` from this directory through `@font-face`.
- `sample-image.pdf` — a one-page PDF carrying `metadata-photo.png` as an
  embedded image and no text, 2.9 KB. Generated with the native image-to-PDF
  writer (`convert2it --format pdf metadata-photo.png`), so the PDF → EPUB tests
  have a real image-only PDF to extract and embed.

- `sample-comic.cbr`, `sample-rar5.cbr`, and `sample-encrypted.rar` — the same
  three-entry comic (a 4x4 PNG `page-1.png`, a second `page-2.png`, and a
  `ComicInfo.xml`) stored as RAR 4, RAR 5, and RAR 5 with its file contents
  encrypted under the password `capy-min13`. The pages were drawn by a throwaway
  Node script from flat colour blocks: a 4x4 RGB PNG is 96 bytes, small enough
  that a two-page comic fits in a test fixture and real enough that the re-packed
  CBZ pages still decode. The archives themselves were written by `rars` 0.13.0's
  own `Builder` (`ArchiveVersion::Rar40` and `Rar50`, `Builder::password` for the
  encrypted one), so no WinRAR licence is involved, and each unencrypted one was
  then confirmed readable by an independent extractor:

  ```sh
  7z t sample-comic.cbr     # Everything is Ok
  7z t sample-rar5.cbr      # Everything is Ok
  ```

  `sample-comic.cbr` compresses `ComicInfo.xml` from 397 to 259 bytes and
  `sample-rar5.cbr` to 283, so both run a real decompressor instead of a copy.
  The encrypted archive still lists its table of contents but refuses the
  contents themselves, which is what the encrypted-input test asserts. `rars`'
  builder refuses a member named `../evil.txt`, so a traversal fixture cannot be
  generated this way; path safety is enforced by the same `safe_archive_path`
  guard the ZIP and TAR fixtures already cover.
- `sample-comic.cb7`, `sample-bzip2.7z`, `sample-encrypted.7z`, and
  `sample-encrypted-header.7z` — the same comic as 7z archives written by 7-Zip
  24.08: one solid LZMA2 block at `mx=9`, one BZip2 archive, one with the
  contents encrypted under `capy-min13`, and one with the contents and the
  headers both encrypted:

  ```sh
  7z a -t7z -mx=9 sample-comic.cb7 page-1.png page-2.png ComicInfo.xml
  7z a -t7z -m0=BZip2 sample-bzip2.7z page-1.png page-2.png ComicInfo.xml
  7z a -t7z -pcapy-min13 sample-encrypted.7z page-1.png page-2.png
  7z a -t7z -pcapy-min13 -mhe=on sample-encrypted-header.7z page-1.png page-2.png
  ```

  7-Zip's own `7z t` passes on the two unencrypted archives. The LZMA2 and BZip2
  pair covers two different codecs, and the two encrypted archives cover the case
  where the entry table is still readable and the case where it is not: the app
  has to refuse both with the same typed error.

- `sample.tar.bz2`, `sample.tar.xz`, `sample.tar.zst`, and `sample.tar.Z` — a
  deterministic two-entry TAR (`hello.txt` with `hello from convert2it\n` and
  `nested/note.txt` with `nested note\n`) compressed with Python's `bz2` and
  `lzma` modules, a raw-block Zstandard frame, and a Python LZW `.Z` encoder
  verified against `uncompress -c`. Generated for this project.
- `sample.ar` — GNU `ar rcs` archive holding `hello.txt` and `note.txt`.
- `sample.cpio` — SVR4 newc CPIO archive holding `hello.txt` and
  `nested/note.txt`, written by the fixture script.
- `sample.lzh` — `lh5.lzh` from the rust-delharc test suite (MIT OR
  Apache-2.0), holding one LH5-compressed `GPL-2` entry (the GPL-2 license
  text, 18,092 bytes).
- `sample.arj` and `sample-stored.arj` — `method2.arj` and `stored.arj` from
  the unarj-rs test suite (MIT), each holding one `LICENSE` entry (the
  Apache-2.0 license text, 11,357 bytes) compressed with ARJ method 2 and
  stored respectively.
- `sample.iso` — a minimal ISO 9660 image with `HELLO.TXT` and
  `NESTED/NOTE.TXT`, written by the fixture script.
- `sample.chm` — a synthetic uncompressed ITSF v3 CHM with `/hello.txt` and
  `/nested/note.txt`, ported from the chm-rs test fixture (Apache-2.0 OR
  LGPL-2.1-or-later).
- `sample.xar` — a minimal XAR with a zlib-compressed TOC and a stored heap
  holding `hello.txt` and `nested/note.txt`, written by the fixture script.
- `sample.rpm` — `rpm-basic-2.3.4-5.el9.noarch.rpm` from the rpm-rs v4 test
  assets (Apache-2.0 OR MIT), an uncompressed newc CPIO payload with six
  regular files.
- `sample.lzma`, `sample.lzma86`, and `sample-bcj.lzma86` — Python `lzma`
  streams: a `.lzma` alone stream, an LZMA86 filter-0 stream, and an LZMA86
  filter-1 stream whose payload contains an x86 relative call so the BCJ
  transform is exercised.
- `sample.b64` — Base64 of `hello.txt` with line wrapping.
- `sample.ihex` — Intel HEX with an extended linear address record and a gap
  between two data records.
- `sample.mslz` — a literal-only MSLZ stream for `hello.txt` with replace byte
  `T`, so the `HELLO.TX_` name restoration can be tested.
- `sample.mub` and `sample-le.mub` — big-endian and little-endian Mub universal
  binaries with x86 and arm slices.
- `sample.simg` — an Android sparse image with raw, fill, don't-care, and
  CRC32 chunks.
- `sample.nsis` and `sample-nsis.exe` — the raw NSIS archive (830 bytes) and
  the PE-stub installer (39 KB) of the `deflate_single_file.exe` fixture from
  the `nsis` crate (Apache-2.0), each packing one `payload.txt`.
- `sample-abc.txt.zst` — `test_fixtures/abc.txt.zst` from ruzstd (MIT),
  decompressing to `abcdefghijklmnopqrstuvwxyz`.
- CAB, MSI, and PPMd fixtures are built in memory by the unit tests in
  `src/archive_formats.rs` with the `cab`, `cfb`, and `ppmd-rust` encoders.
- WIM and Android Logical Partition (`.lpimg`) fixtures are built in memory
  by the unit tests in `src/wim.rs` and `src/lpimg.rs`.


## Metadata fixtures

These carry known bytes so a conversion can be checked for preserving them.
Everything in them was generated for this project: the pixels are a 32x24
gradient and the audio is one second of a 440 Hz sine, both written by
[`make-metadata-fixtures.mjs`](make-metadata-fixtures.mjs); the EXIF block, the
ICC profile and the ID3v2/FLAC tag blocks were written by the same script; and
the M4A and Opus containers were muxed by FFmpeg 9.1 from those same sources. No
third-party media is included.

Regenerate them, with the app built, from this directory:

```sh
CONVERT2IT=../../target/debug/convert2it node make-metadata-fixtures.mjs .
```

The JPEG, PNG, MP3 and FLAC fixtures are byte-identical every time. The two
FFmpeg-muxed files embed the encoder version, so their bytes change with the
FFmpeg release while their tags do not.

- `metadata-photo.jpg` and `metadata-photo.png` — the same 32x24 gradient in
  two containers, each carrying the same EXIF TIFF stream and an ICC profile.
  The EXIF block has IFD0 tags (Make `Convert2it`, Model `Metadata Test`,
  Software `convert2it`, DateTime `2026:11:24 12:00:00`, Orientation 6,
  72 dpi), an Exif IFD (DateTimeOriginal, ExposureTime 1/125, FNumber 2.8,
  ISO 200, FocalLength 35 mm, LensModel `Test Lens`) and a GPS IFD
  (GPSVersionID, latitude 40°26'46"N). The ICC profile is a minimal v2 RGB
  matrix profile with `desc` and `wtpt` tags; it is structurally valid but is
  not a colour-accurate sRGB profile, because the tests compare the bytes
  rather than render through them. The JPEG stores the EXIF in APP1 and the
  profile in APP2; the PNG stores them in `eXIf` and `iCCP`.
- `metadata-tone.mp3` — 1 s of 440 Hz at 192 kbps, with an ID3v2.3 tag
  (TIT2 `Waves`, TPE1 `Grüße`, TALB `Metadata Album`, TPE2 `Album Artist`,
  TRCK `3/12`, TCON `Ambient`, TYER `2026`, COMM, and a `front cover` APIC
  holding an 8x8 PNG).
- `metadata-tone.flac` — the same tone in FLAC with a Vorbis comment block
  (TITLE, ARTIST, ALBUM, ALBUMARTIST, TRACKNUMBER 3, TRACKTOTAL 12, GENRE,
  DATE, COMMENT) and a FLAC `PICTURE` block (front cover, `image/png`, the same
  8x8 PNG).
- `metadata-tone.m4a` — AAC in M4A with the same fields in an iTunes `ilst`
  atom and the cover in `covr`, muxed by FFmpeg 9.1:

  ```sh
  ffmpeg -i base.wav -i cover.png -map 0:a -map 1:v -c:a aac -b:a 192k \
    -c:v mjpeg -disposition:v attached_pic \
    -metadata title=Waves -metadata artist=Grüße \
    -metadata album="Metadata Album" -metadata album_artist="Album Artist" \
    -metadata track=3 -metadata genre=Ambient -metadata date=2026-11-24 \
    -metadata comment="recorded for the metadata test" metadata-tone.m4a
  ```
- `metadata-tone.opus` — the same tone as Ogg Opus with the text fields in its
  `OpusTags` packet (FFmpeg's Ogg muxer does not write `METADATA_BLOCK_PICTURE`
  for an attached picture, so this one carries no cover):

  ```sh
  ffmpeg -i base.wav -c:a libopus -b:a 96k \
    -metadata:s:a:0 title=Waves -metadata:s:a:0 artist=Grüße \
    -metadata:s:a:0 album="Metadata Album" -metadata:s:a:0 track=3 \
    -metadata:s:a:0 genre=Ambient -metadata:s:a:0 date=2026-11-24 \
    metadata-tone.opus
  ```

## Office document fixtures

Six of these containers are the formats the office reader accepts and five are
the ways it refuses one. Every byte was written for this project by
[`make-office-fixtures.mjs`](make-office-fixtures.mjs): a docx, xlsx or pptx is a
ZIP of XML parts the script writes, an odt or ods is the same with the
OpenDocument `mimetype` entry first and uncompressed, and the xls is a BIFF8
workbook in an OLE2 compound file. No third-party document, template or library
output is included, so there is no licence attached to these files beyond the
repository's own.

Regenerate them from this directory with Node:

```sh
node make-office-fixtures.mjs .
```

The output is deterministic — one fixed 1980-01-01 timestamp per ZIP entry, no
extra fields, no container randomisation — so regenerating leaves the working
tree clean.

- `sample-office.docx` — one heading, one paragraph containing a tab, a line
  break, a deleted run, a field instruction and a text box, a nested bullet
  list, a three-column table with a spanning cell, and a closing paragraph with
  an escaped ampersand. It is the document fixture for the whole text shape:
  headings, list indentation, tables in reading order, and the three things that
  must *not* appear in the output (deleted text, field instructions, text-box
  text).
- `sample-office-empty.docx` — a document part whose body holds nothing but its
  section properties. The reader must report a document with no extractable body
  rather than write an empty file.
- `sample-office-corrupt.docx` — a valid ZIP with none of a docx's parts. The
  package says it is not a document, whatever the file is called.
- `sample-office-plain.zip` — a ZIP of two text files, which is an archive and
  not an office document. It pins that the office sniff does not claim every
  package.
- `sample-office-encrypted.docx` — an OLE2 container with the
  `EncryptedPackage` stream name, which is how Word stores a password-protected
  document. The reader must report it as encrypted, not as corrupt.
- `sample-office.pptx` — two slides whose part names are in the opposite order
  to the presentation: `slide2.xml` is first in `ppt/presentation.xml` and
  `slide1.xml` second. Reading the parts in name order would produce the wrong
  deck, so the text says which order is right.
- `sample-office.odt` — an OpenDocument text with a heading, a paragraph using
  `text:s` and `text:tab`, a list, a table whose last row repeats a cell twice,
  and the million-row empty remainder LibreOffice writes for the rest of the
  sheet.
- `sample-office-encrypted.odt` — an OpenDocument text whose manifest records
  `encryption-data`. OpenDocument encryption is declared in the manifest rather
  than by changing the container, so the package still looks readable.
- `sample-office.xlsx` — two sheets: `Inventory`, with shared strings, an
  integer, a fractional number, two booleans and two date-formatted serials
  (a date and a date with a time), and `Notes`, with one cell. Covers the
  one-file-per-sheet CSV shape, the typed JSON shape and the empty-second-sheet
  case.
- `sample-office.xls` — the same idea in the legacy binary format: a BIFF8
  workbook with one sheet, a shared-string table, two numbers and two booleans,
  inside an OLE2 compound file whose `Workbook` stream is padded past the
  4096-byte mini-stream cutoff so it lives in ordinary sectors.
- `sample-office.ods` — an OpenDocument spreadsheet with one sheet of two
  columns, read through the same path as the xlsx.

## Ebooks

No EPUB, MOBI or AZW3 file is committed. Ebook fixtures are built in
`native/src/test_support.rs`, byte for byte from the specification — a stored
`mimetype` entry first, `META-INF/container.xml`, the OPF package, a navigation
document for EPUB 3 or an NCX for EPUB 2, and the content documents — so the
reader is tested against a container written by hand rather than against a
copyrighted book, and the writer is tested against a shape it did not produce.
Reading real books was verified outside the suite against `rbook`'s own test
epubs, which stay in its crate; see `reports/ILGT-19.md` in the crew drive.

## Tracing fixtures

- `trace-logo.png` and `trace-photo.png` — the two vector-tracing fixtures, drawn
  from arithmetic by [`make-trace-fixtures.py`](make-trace-fixtures.py) with no
  third-party pixels, no photograph and nothing beyond the standard library's
  `zlib`. `trace-logo.png` is 240x180 with exactly five flat colours and hard
  edges, so a faithful trace reproduces it almost exactly; `trace-photo.png` is
  320x240 with gradients, curved boundaries and deterministic grain, 9834
  colours, so a trace can only approximate it. Regenerate both with:

  ```sh
  python3 make-trace-fixtures.py .
  ```

  Both are deterministic, so a regenerated file is byte-identical to the
  committed one. `src/trace.rs` traces each one, renders the result back through
  `resvg` and compares it against the source.

## ImageMagick subset fixtures

- `imagemagick/` — 16×12 fixtures written by ImageMagick 6.9.11 from
  `source.png` (16×12) and `source-square.png` (16×16): PCX, SGI, Sun Raster,
  PFM, DPX, FITS, PDB, PICT, EXR, the JPEG 2000 family (`jp2`, `j2k`, `j2c`,
  `jpc`, `jpm`), PSB, pyramid TIFF, CUR, XPM, XBM, WBMP, VST, raw G3 fax, raw
  RGB (16×16), JPS, PNM and a JPEG. They are independent encoder outputs, so
  the tests exercise the decoders against files this app did not write.
- `imagemagick/sample.epi`, `sample.eps`, and `sample.ps` — the 16×12 source as
  Encapsulated PostScript Interchange (ImageMagick 6.9.11's EPI writer),
  Encapsulated PostScript (Ghostscript 10.00.0 `eps2write`), and PostScript
  (Ghostscript 10.00.0 `ps2write` with a fixed 16×12 page). The tests render
  them through the pure-Rust `stet` interpreter at 72 dpi. The PostScript,
  PCL, MPC, XPS and Type 1 fixtures are marked `-text` in
  `native/testdata/.gitattributes`, so a Windows checkout with `core.autocrlf`
  keeps their binary data and byte-exact streams intact.
- `imagemagick/sample.pcl` — the 16×12 source written by ImageMagick 6.9.11 as
  PCL 5e RGB raster graphics. The test decodes it and also round-trips this
  app's own PCL writer.
- `imagemagick/sample.mpc` and `sample.cache` — the 16×12 source written by
  ImageMagick 6.9.11 as an ImageMagick 6 Q16 MPC header and its companion
  pixel cache. The header carries `magick-signature=1951341353`; the cache is
  8 bytes per pixel in blue, green, red, opacity order. The test checks this
  app's MPC writer against the same layout.
- `imagemagick/sample.xps` — a hand-built valid XPS package (ZIP with
  `_rels/.rels`, `[Content_Types].xml`, `FixedDocumentSequence.fdseq`,
  `Documents/1/FixedDocument.fdoc`, and `Documents/1/Pages/1.fpage`). Its
  96×72-DIP fixed page draws a red full-page path and a blue path from
  (24, 18) to (72, 54), so the test can check both the page size and two
  known colours. Generated for this project, with no third-party content.
- `imagemagick/sample.pfa` and `sample.pfb` — a hand-generated minimal
  PostScript Type 1 font named `ConvertTest` with `.notdef`, `A`, `B`, and
  `space`, in ASCII PFA and binary PFB form. The decoder renders an 800×480
  specimen grid from the font's own charstrings; the test checks the size and
  that glyph ink is present. Generated for this project.
- `extra-images/` — generated from the same 16×12 source with no third-party
  media: `sample.dcm` is an 8-bit RGB Explicit VR Little Endian DICOM;
  `sample.dng`, `sample.dcr` and `sample.sti` are TIFF containers carrying an
  embedded JPEG preview (the decoder extracts the largest preview);
  `sample.kra` and `sample.krz` are Krita ZIP archives with
  `mergedimage.png`/`preview.png`.
