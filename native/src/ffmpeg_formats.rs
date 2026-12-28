// SPDX-License-Identifier: GPL-2.0-or-later

//! The remaining real FFmpeg output formats from the site's FFmpeg handler.
//!
//! The site builds its FFmpeg format list from `ffmpeg -formats`; this table
//! is the native equivalent for the formats the site exposes as outputs and
//! the app did not already model. Each entry names the muxer and the codec
//! arguments ffmpeg needs; an empty argument list lets ffmpeg pick its own
//! default codec for the muxer, which is what the site's handler does.

use serde::{Deserialize, Serialize};

pub(crate) const EVEN_SCALE: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FfmpegKind {
    Video,
    Audio,
    Image,
    Subtitle,
}

pub struct FfmpegFormatSpec {
    pub format: FfmpegFormat,
    pub extension: &'static str,
    pub extension_upper: &'static str,
    pub label: &'static str,
    pub kind: FfmpegKind,
    pub muxer: &'static str,
    pub video_args: &'static [&'static str],
    pub audio_args: &'static [&'static str],
    pub subtitle_args: &'static [&'static str],
    pub silent: bool,
    pub strict: bool,
}

macro_rules! ffmpeg_formats {
    ($( $variant:ident => $extension:literal, $upper:literal, $label:literal, $kind:ident, $muxer:literal, $video:expr, $audio:expr, $subtitle:expr, $silent:literal, $strict:literal );* $(;)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        #[repr(usize)]
        pub enum FfmpegFormat { $( $variant, )* }

        pub const FFMPEG_FORMATS: &[FfmpegFormatSpec] = &[
            $( FfmpegFormatSpec {
                format: FfmpegFormat::$variant,
                extension: $extension,
                extension_upper: $upper,
                label: $label,
                kind: FfmpegKind::$kind,
                muxer: $muxer,
                video_args: $video,
                audio_args: $audio,
                subtitle_args: $subtitle,
                silent: $silent,
                strict: $strict,
            }, )*
        ];

        impl FfmpegFormat {
            pub const ALL: &'static [Self] = &[ $( Self::$variant, )* ];

            pub fn spec(self) -> &'static FfmpegFormatSpec {
                &FFMPEG_FORMATS[self as usize]
            }
        }
    };
}

ffmpeg_formats! {
    A64 => "a64", "A64", "a64 - video for Commodore 64", Video, "a64", &[], &[], &[], true, false;
    Ac4 => "ac4", "AC4", "raw AC-4", Audio, "ac4", &[], &[], &[], false, false;
    Adx => "adx", "ADX", "CRI ADX", Audio, "adx", &[], &[], &[], false, false;
    Aea => "aea", "AEA", "MD STUDIO audio", Audio, "aea", &[], &[], &[], false, false;
    Alaw => "alaw", "ALAW", "PCM A-law", Audio, "alaw", &[], &[], &[], false, false;
    Alp => "alp", "ALP", "LEGO Racers ALP", Audio, "alp", &[], &["-ar", "22050", "-ac", "1"], &[], false, false;
    Amr => "amr", "AMR", "3GPP AMR", Audio, "amr", &[], &[], &[], false, false;
    Apm => "apm", "APM", "Ubisoft Rayman 2 APM", Audio, "apm", &[], &[], &[], false, false;
    Aptx => "aptx", "APTX", "raw aptX (Audio Processing Technology for Bluetooth)", Audio, "aptx", &[], &[], &[], false, false;
    AptxHd => "aptx_hd", "APTX_HD", "raw aptX HD (Audio Processing Technology for Bluetooth)", Audio, "aptx_hd", &[], &[], &[], false, false;
    Apv => "apv", "APV", "APV raw bitstream", Video, "apv", &[], &[], &[], true, false;
    ArgoAsf => "argo_asf", "ARGO_ASF", "Argonaut Games ASF", Audio, "argo_asf", &[], &[], &[], false, false;
    ArgoCvg => "argo_cvg", "ARGO_CVG", "Argonaut Games CVG", Audio, "argo_cvg", &[], &[], &[], false, false;
    Ast => "ast", "AST", "AST (Audio Stream)", Audio, "ast", &[], &[], &[], false, false;
    Avm2 => "avm2", "AVM2", "SWF (ShockWave Flash) (AVM2)", Video, "avm2", &["-pix_fmt", "yuv420p", "-vf", EVEN_SCALE], &[], &[], false, false;
    Bit => "bit", "BIT", "G.729 BIT file format", Audio, "bit", &[], &[], &[], false, false;
    Caf => "caf", "CAF", "Apple CAF (Core Audio Format)", Audio, "caf", &[], &[], &[], false, false;
    Codec2 => "codec2", "CODEC2", "codec2 .c2 muxer", Audio, "codec2", &[], &[], &[], false, false;
    Codec2Raw => "codec2raw", "CODEC2RAW", "raw codec2 muxer", Audio, "codec2raw", &[], &[], &[], false, false;
    Daud => "daud", "DAUD", "D-Cinema audio", Audio, "daud", &[], &["-ar", "96000", "-ac", "6"], &[], false, false;
    Dfpwm => "dfpwm", "DFPWM", "raw DFPWM1a", Audio, "dfpwm", &[], &[], &[], false, false;
    Dts => "dts", "DTS", "raw DTS", Audio, "dts", &[], &[], &[], false, true;
    Eac3 => "eac3", "EAC3", "raw E-AC-3", Audio, "eac3", &[], &[], &[], false, false;
    F32be => "f32be", "F32BE", "PCM 32-bit floating-point big-endian", Audio, "f32be", &[], &[], &[], false, false;
    F32le => "f32le", "F32LE", "PCM 32-bit floating-point little-endian", Audio, "f32le", &[], &[], &[], false, false;
    F64be => "f64be", "F64BE", "PCM 64-bit floating-point big-endian", Audio, "f64be", &[], &[], &[], false, false;
    F64le => "f64le", "F64LE", "PCM 64-bit floating-point little-endian", Audio, "f64le", &[], &[], &[], false, false;
    FilmCpk => "film_cpk", "FILM_CPK", "Sega FILM / CPK", Video, "film_cpk", &["-pix_fmt", "yuv420p", "-vf", EVEN_SCALE], &[], &[], false, false;
    Filmstrip => "filmstrip", "FILMSTRIP", "Adobe Filmstrip", Video, "filmstrip", &["-pix_fmt", "rgba"], &[], &[], true, false;
    Fits => "fits", "FITS", "Flexible Image Transport System", Image, "fits", &[], &[], &[], true, false;
    G722 => "g722", "G722", "raw G.722", Audio, "g722", &[], &[], &[], false, false;
    G726 => "g726", "G726", "raw big-endian G.726 (\"left-justified\")", Audio, "g726", &[], &["-ar", "8000", "-ac", "1"], &[], false, false;
    G726le => "g726le", "G726LE", "raw little-endian G.726 (\"right-justified\")", Audio, "g726le", &[], &["-ar", "8000", "-ac", "1"], &[], false, false;
    Gsm => "gsm", "GSM", "raw GSM", Audio, "gsm", &[], &["-c:a", "libgsm", "-ar", "8000", "-ac", "1"], &[], false, false;
    Iamf => "iamf", "IAMF", "Raw Immersive Audio Model and Formats", Audio, "iamf", &[], &[], &[], false, false;
    Ircam => "ircam", "IRCAM", "Berkeley/IRCAM/CARL Sound Format", Audio, "ircam", &[], &[], &[], false, false;
    Ismv => "ismv", "ISMV", "ISMV/ISMA (Smooth Streaming)", Video, "ismv", &["-pix_fmt", "yuv420p", "-vf", EVEN_SCALE], &[], &[], false, false;
    Ivf => "ivf", "IVF", "On2 IVF", Video, "ivf", &["-pix_fmt", "yuv420p", "-vf", EVEN_SCALE], &[], &[], true, false;
    Kvag => "kvag", "KVAG", "Simon & Schuster Interactive VAG", Audio, "kvag", &[], &[], &[], false, false;
    Latm => "latm", "LATM", "LOAS/LATM", Audio, "latm", &[], &[], &[], false, false;
    Lbc => "lbc", "LBC", "iLBC storage", Audio, "ilbc", &[], &[], &[], false, false;
    Lc3 => "lc3", "LC3", "LC3 (Low Complexity Communication Codec)", Audio, "lc3", &[], &[], &[], false, false;
    Lrc => "lrc", "LRC", "LRC lyrics", Subtitle, "lrc", &[], &[], &[], true, false;
    Mcc => "mcc", "MCC", "MacCaption", Subtitle, "mcc", &[], &[], &[], true, false;
    Mlp => "mlp", "MLP", "raw MLP", Audio, "mlp", &[], &[], &[], false, true;
    Mmf => "mmf", "MMF", "Yamaha SMAF", Audio, "mmf", &[], &[], &[], false, false;
    Mp2 => "mp2", "MP2", "MP2 (MPEG audio layer 2)", Audio, "mp2", &[], &[], &[], false, false;
    Mulaw => "mulaw", "MULAW", "PCM mu-law", Audio, "mulaw", &[], &[], &[], false, false;
    Obu => "obu", "OBU", "AV1 low overhead OBU", Video, "obu", &["-pix_fmt", "yuv420p", "-vf", EVEN_SCALE], &[], &[], true, false;
    Oga => "oga", "OGA", "Ogg Audio", Audio, "oga", &[], &[], &[], false, false;
    Oma => "oma", "OMA", "Sony OpenMG audio", Audio, "oma", &[], &[], &[], false, false;
    Pdv => "pdv", "PDV", "PlayDate Video", Video, "pdv", &[], &[], &[], true, false;
    Psp => "psp", "PSP", "PSP MP4 (MPEG-4 Part 14)", Video, "psp", &["-pix_fmt", "yuv420p", "-vf", EVEN_SCALE], &[], &[], false, false;
    Qta => "qta", "QTA", "QuickTime Audio", Audio, "mov", &[], &[], &[], false, false;
    Rawvideo => "rawvideo", "RAWVIDEO", "raw video", Video, "rawvideo", &["-pix_fmt", "yuv420p", "-vf", EVEN_SCALE], &[], &[], true, false;
    Rcwt => "rcwt", "RCWT", "RCWT (Raw Captions With Time)", Subtitle, "rcwt", &[], &[], &[], true, false;
    Rso => "rso", "RSO", "Lego Mindstorms RSO", Audio, "rso", &[], &[], &[], false, false;
    S16be => "s16be", "S16BE", "PCM signed 16-bit big-endian", Audio, "s16be", &[], &[], &[], false, false;
    S16le => "s16le", "S16LE", "PCM signed 16-bit little-endian", Audio, "s16le", &[], &[], &[], false, false;
    S24be => "s24be", "S24BE", "PCM signed 24-bit big-endian", Audio, "s24be", &[], &[], &[], false, false;
    S24le => "s24le", "S24LE", "PCM signed 24-bit little-endian", Audio, "s24le", &[], &[], &[], false, false;
    S32be => "s32be", "S32BE", "PCM signed 32-bit big-endian", Audio, "s32be", &[], &[], &[], false, false;
    S32le => "s32le", "S32LE", "PCM signed 32-bit little-endian", Audio, "s32le", &[], &[], &[], false, false;
    S8 => "s8", "S8", "PCM signed 8-bit", Audio, "s8", &[], &[], &[], false, false;
    Sbc => "sbc", "SBC", "raw SBC", Audio, "sbc", &[], &[], &[], false, false;
    Scc => "scc", "SCC", "Scenarist Closed Captions", Subtitle, "scc", &[], &[], &[], true, false;
    Smjpeg => "smjpeg", "SMJPEG", "Loki SDL MJPEG", Video, "smjpeg", &["-pix_fmt", "yuvj420p", "-vf", EVEN_SCALE], &[], &[], false, false;
    Sox => "sox", "SOX", "SoX (Sound eXchange) native", Audio, "sox", &[], &[], &[], false, false;
    Spdif => "spdif", "SPDIF", "IEC 61937 (used on S/PDIF - IEC958)", Audio, "spdif", &[], &[], &[], false, false;
    Spx => "spx", "SPX", "Ogg Speex", Audio, "spx", &[], &[], &[], false, false;
    Tco => "tco", "TCO", "raw G.723.1", Audio, "g723_1", &[], &["-c:a", "g723_1", "-ar", "8000", "-ac", "1"], &[], false, false;
    Truehd => "truehd", "TRUEHD", "raw TrueHD", Audio, "truehd", &[], &[], &[], false, true;
    Tta => "tta", "TTA", "TTA (True Audio)", Audio, "tta", &[], &[], &[], false, false;
    U16be => "u16be", "U16BE", "PCM unsigned 16-bit big-endian", Audio, "u16be", &[], &[], &[], false, false;
    U16le => "u16le", "U16LE", "PCM unsigned 16-bit little-endian", Audio, "u16le", &[], &[], &[], false, false;
    U24be => "u24be", "U24BE", "PCM unsigned 24-bit big-endian", Audio, "u24be", &[], &[], &[], false, false;
    U24le => "u24le", "U24LE", "PCM unsigned 24-bit little-endian", Audio, "u24le", &[], &[], &[], false, false;
    U32be => "u32be", "U32BE", "PCM unsigned 32-bit big-endian", Audio, "u32be", &[], &[], &[], false, false;
    U32le => "u32le", "U32LE", "PCM unsigned 32-bit little-endian", Audio, "u32le", &[], &[], &[], false, false;
    U8 => "u8", "U8", "PCM unsigned 8-bit", Audio, "u8", &[], &[], &[], false, false;
    Vc1test => "vc1test", "VC1TEST", "VC-1 test bitstream", Video, "vc1test", &[], &[], &[], true, false;
    Vidc => "vidc", "VIDC", "PCM Archimedes VIDC", Audio, "vidc", &[], &[], &[], false, false;
    Voc => "voc", "VOC", "Creative Voice", Audio, "voc", &[], &[], &[], false, false;
    W64 => "w64", "W64", "Sony Wave64", Audio, "w64", &[], &[], &[], false, false;
    Wsaud => "wsaud", "WSAUD", "Westwood Studios audio", Audio, "wsaud", &[], &[], &[], false, false;
    Wv => "wv", "WV", "raw WavPack", Audio, "wv", &[], &[], &[], false, false;
}

/// The FFmpeg demuxer for each input extension the site's FFmpeg handler
/// exposes and the app did not already read. Raw PCM, ADPCM and the other
/// headerless formats need `-f <demuxer>` before `-i`; ffmpeg cannot probe
/// them from the bytes or the extension alone.
pub const FFMPEG_INPUT_DEMUXERS: &[(&str, &str)] = &[
    ("3dostr", "3dostr"),
    ("4xm", "4xm"),
    ("aa", "aa"),
    ("ace", "ace"),
    ("acm", "acm"),
    ("act", "act"),
    ("adf", "adf"),
    ("adp", "adp"),
    ("ads", "ads"),
    ("adx", "adx"),
    ("aea", "aea"),
    ("afc", "afc"),
    ("aix", "aix"),
    ("alaw", "alaw"),
    ("alias_pix", "alias_pix"),
    ("alp", "alp"),
    ("anm", "anm"),
    ("apac", "apac"),
    ("apc", "apc"),
    ("apm", "apm"),
    ("aptx", "aptx"),
    ("aptx_hd", "aptx_hd"),
    ("apv", "apv"),
    ("argo_asf", "argo_asf"),
    ("argo_brp", "argo_brp"),
    ("argo_cvg", "argo_cvg"),
    ("asf_o", "asf_o"),
    ("ast", "ast"),
    ("au", "au"),
    ("avr", "avr"),
    ("avs", "avs"),
    ("avs2", "avs2"),
    ("avs3", "avs3"),
    ("bethsoftvid", "bethsoftvid"),
    ("bfi", "bfi"),
    ("bfstm", "bfstm"),
    ("binka", "binka"),
    ("bit", "bit"),
    ("bitpacked", "bitpacked"),
    ("bmv", "bmv"),
    ("boa", "boa"),
    ("bonk", "bonk"),
    ("brender_pix", "brender_pix"),
    ("brstm", "brstm"),
    ("c93", "c93"),
    ("cavsvideo", "cavsvideo"),
    ("cdg", "cdg"),
    ("cdxl", "cdxl"),
    ("cine", "cine"),
    ("codec2", "codec2"),
    ("codec2raw", "codec2raw"),
    ("daud", "daud"),
    ("dcstr", "dcstr"),
    ("derf", "derf"),
    ("dfa", "dfa"),
    ("dfpwm", "dfpwm"),
    ("dhav", "dhav"),
    ("dirac", "dirac"),
    ("dnxhd", "dnxhd"),
    ("dsf", "dsf"),
    ("dsicin", "dsicin"),
    ("dss", "dss"),
    ("dtshd", "dtshd"),
    ("dv", "dv"),
    ("dvbsub", "dvbsub"),
    ("dvbtxt", "dvbtxt"),
    ("dxa", "dxa"),
    ("ea", "ea"),
    ("ea_cdata", "ea_cdata"),
    ("epaf", "epaf"),
    ("evc", "evc"),
    ("f32be", "f32be"),
    ("f32le", "f32le"),
    ("f64be", "f64be"),
    ("f64le", "f64le"),
    ("film_cpk", "film_cpk"),
    ("filmstrip", "filmstrip"),
    ("fits", "fits"),
    ("flic", "flic"),
    ("frm", "frm"),
    ("fsb", "fsb"),
    ("fwse", "fwse"),
    ("g722", "g722"),
    ("g726", "g726"),
    ("g726le", "g726le"),
    ("g728", "g728"),
    ("g729", "g729"),
    ("gdv", "gdv"),
    ("genh", "genh"),
    ("gsm", "gsm"),
    ("gxf", "gxf"),
    ("h261", "h261"),
    ("h263", "h263"),
    ("h264", "h264"),
    ("hca", "hca"),
    ("hcom", "hcom"),
    ("hnm", "hnm"),
    ("hxvs", "hxvs"),
    ("iamf", "iamf"),
    ("idcin", "idcin"),
    ("idf", "idf"),
    ("iff", "iff"),
    ("ifv", "ifv"),
    ("ingenient", "ingenient"),
    ("ipmovie", "ipmovie"),
    ("ipu", "ipu"),
    ("ircam", "ircam"),
    ("iss", "iss"),
    ("iv8", "iv8"),
    ("ivr", "ivr"),
    ("jpegxl_anim", "jpegxl_anim"),
    ("jv", "jv"),
    ("kux", "kux"),
    ("kvag", "kvag"),
    ("laf", "laf"),
    ("lbc", "ilbc"),
    ("lc3", "lc3"),
    ("live_flv", "live_flv"),
    ("lmlm4", "lmlm4"),
    ("loas", "loas"),
    ("lrc", "lrc"),
    ("luodat", "luodat"),
    ("lvf", "lvf"),
    ("lxf", "lxf"),
    ("mca", "mca"),
    ("mcc", "mcc"),
    ("mgsts", "mgsts"),
    ("mj2", "mj2"),
    ("mjpeg_2000", "mjpeg_2000"),
    ("mjpg", "mjpeg"),
    ("mlp", "mlp"),
    ("mlv", "mlv"),
    ("mm", "mm"),
    ("mmf", "mmf"),
    ("mods", "mods"),
    ("moflex", "moflex"),
    ("mpc", "mpc"),
    ("mpc8", "mpc8"),
    ("mpegvideo", "mpegvideo"),
    ("msf", "msf"),
    ("msnwctcp", "msnwctcp"),
    ("msp", "msp"),
    ("mtaf", "mtaf"),
    ("mtv", "mtv"),
    ("mulaw", "mulaw"),
    ("musx", "musx"),
    ("mv", "mv"),
    ("mxg", "mxg"),
    ("nc", "nc"),
    ("nistsphere", "nistsphere"),
    ("nsp", "nsp"),
    ("nsv", "nsv"),
    ("nut", "nut"),
    ("nuv", "nuv"),
    ("oma", "oma"),
    ("osq", "osq"),
    ("paf", "paf"),
    ("pdv", "pdv"),
    ("pmp", "pmp"),
    ("pp_bnk", "pp_bnk"),
    ("psxstr", "psxstr"),
    ("pva", "pva"),
    ("pvf", "pvf"),
    ("qcp", "qcp"),
    ("qoa", "qoa"),
    ("qta", "mov"),
    ("r3d", "r3d"),
    ("rawvideo", "rawvideo"),
    ("rcwt", "rcwt"),
    ("redspark", "redspark"),
    ("rka", "rka"),
    ("rl2", "rl2"),
    ("rm", "rm"),
    ("roq", "roq"),
    ("rpl", "rpl"),
    ("rsd", "rsd"),
    ("rso", "rso"),
    ("s16be", "s16be"),
    ("s16le", "s16le"),
    ("s24be", "s24be"),
    ("s24le", "s24le"),
    ("s32be", "s32be"),
    ("s32le", "s32le"),
    ("s337m", "s337m"),
    ("s8", "s8"),
    ("sbc", "sbc"),
    ("sbg", "sbg"),
    ("scc", "scc"),
    ("scd", "scd"),
    ("sdns", "sdns"),
    ("sdr2", "sdr2"),
    ("sds", "sds"),
    ("sdx", "sdx"),
    ("ser", "ser"),
    ("sga", "sga"),
    ("shn", "shn"),
    ("siff", "siff"),
    ("simbiosis_imx", "simbiosis_imx"),
    ("sln", "sln"),
    ("smjpeg", "smjpeg"),
    ("smk", "smk"),
    ("smush", "smush"),
    ("sol", "sol"),
    ("sox", "sox"),
    ("spdif", "spdif"),
    ("svag", "svag"),
    ("svs", "svs"),
    ("swf", "swf"),
    ("tak", "tak"),
    ("tco", "g723_1"),
    ("tedcaptions", "tedcaptions"),
    ("thp", "thp"),
    ("tiertexseq", "tiertexseq"),
    ("tmv", "tmv"),
    ("truehd", "truehd"),
    ("txd", "txd"),
    ("ty", "ty"),
    ("u16be", "u16be"),
    ("u16le", "u16le"),
    ("u24be", "u24be"),
    ("u24le", "u24le"),
    ("u32be", "u32be"),
    ("u32le", "u32le"),
    ("u8", "u8"),
    ("usm", "usm"),
    ("v210", "v210"),
    ("v210x", "v210x"),
    ("vag", "vag"),
    ("vc1", "vc1"),
    ("vc1test", "vc1test"),
    ("vidc", "vidc"),
    ("vividas", "vividas"),
    ("vivo", "vivo"),
    ("vmd", "vmd"),
    ("voc", "voc"),
    ("vpk", "vpk"),
    ("vqf", "vqf"),
    ("vvc", "vvc"),
    ("w64", "w64"),
    ("wady", "wady"),
    ("wavarc", "wavarc"),
    ("wc3movie", "wc3movie"),
    ("wsaud", "wsaud"),
    ("wsd", "wsd"),
    ("wsvqa", "wsvqa"),
    ("wve", "wve"),
    ("xa", "xa"),
    ("xbin", "xbin"),
    ("xmd", "xmd"),
    ("xmv", "xmv"),
    ("xvag", "xvag"),
    ("xwma", "xwma"),
    ("yop", "yop"),
    ("yuv4mpegpipe", "yuv4mpegpipe"),
];

/// The demuxer name for an input extension in the table above.
pub fn input_demuxer(extension: &str) -> Option<&'static str> {
    FFMPEG_INPUT_DEMUXERS
        .iter()
        .find(|(name, _)| *name == extension)
        .map(|(_, demuxer)| *demuxer)
}
