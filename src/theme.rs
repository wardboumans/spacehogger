//! Colours and file-type categories.

use eframe::egui::Color32;

pub const ACCENT: Color32 = Color32::from_rgb(99, 102, 241);

/// Hues used for folder depth colouring (Tailwind 500-ish).
const HUES: [Color32; 8] = [
    Color32::from_rgb(99, 102, 241),  // indigo
    Color32::from_rgb(20, 184, 166),  // teal
    Color32::from_rgb(245, 158, 11),  // amber
    Color32::from_rgb(244, 63, 94),   // rose
    Color32::from_rgb(14, 165, 233),  // sky
    Color32::from_rgb(139, 92, 246),  // violet
    Color32::from_rgb(16, 185, 129),  // emerald
    Color32::from_rgb(249, 115, 22),  // orange
];

const NEUTRAL: Color32 = Color32::from_rgb(113, 113, 122);

pub fn hue(depth: usize) -> Color32 {
    HUES[depth % HUES.len()]
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn lighten(c: Color32, t: f32) -> Color32 {
    mix(c, Color32::WHITE, t)
}

pub fn darken(c: Color32, t: f32) -> Color32 {
    mix(c, Color32::BLACK, t)
}

/// Readable text colour on top of `bg`.
pub fn text_on(bg: Color32) -> Color32 {
    let lum = 0.2126 * bg.r() as f32 + 0.7152 * bg.g() as f32 + 0.0722 * bg.b() as f32;
    if lum > 150.0 {
        Color32::from_rgb(24, 24, 27)
    } else {
        Color32::from_rgb(250, 250, 250)
    }
}

/// Colours for the treemap, depending on light/dark theme.
#[derive(Clone, Copy)]
pub struct Palette {
    pub map_bg: Color32,
    base: Color32,
    body_t: f32,
    header_t: f32,
    file_t: f32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Palette {
                map_bg: Color32::from_rgb(17, 17, 20),
                base: Color32::from_rgb(24, 24, 27),
                body_t: 0.16,
                header_t: 0.85,
                file_t: 0.62,
            }
        } else {
            Palette {
                map_bg: Color32::from_rgb(235, 235, 240),
                base: Color32::from_rgb(252, 252, 253),
                body_t: 0.12,
                header_t: 0.78,
                file_t: 0.50,
            }
        }
    }
    pub fn folder_body(&self, hue: Color32) -> Color32 {
        mix(self.base, hue, self.body_t)
    }
    pub fn folder_header(&self, hue: Color32) -> Color32 {
        mix(self.base, hue, self.header_t)
    }
    pub fn file(&self, hue: Color32) -> Color32 {
        mix(self.base, hue, self.file_t)
    }
    pub fn neutral_folder_body(&self) -> Color32 {
        mix(self.base, NEUTRAL, 0.12)
    }
    pub fn neutral_folder_header(&self) -> Color32 {
        mix(self.base, NEUTRAL, 0.45)
    }
    pub fn free(&self) -> Color32 {
        mix(self.base, NEUTRAL, 0.10)
    }
    pub fn rest(&self) -> Color32 {
        mix(self.base, NEUTRAL, 0.28)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Category {
    #[default]
    Other,
    Video,
    Audio,
    Image,
    Archive,
    Document,
    Code,
    Program,
    AiModel,
    System,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Video,
        Category::Audio,
        Category::Image,
        Category::Archive,
        Category::Document,
        Category::Code,
        Category::Program,
        Category::AiModel,
        Category::System,
        Category::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Other => "Other",
            Category::Video => "Video",
            Category::Audio => "Audio",
            Category::Image => "Images",
            Category::Archive => "Archives & disk images",
            Category::Document => "Documents",
            Category::Code => "Code & data",
            Category::Program => "Programs & libraries",
            Category::AiModel => "AI models",
            Category::System => "System & temp",
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            Category::Other => NEUTRAL,
            Category::Video => Color32::from_rgb(244, 63, 94),
            Category::Audio => Color32::from_rgb(236, 72, 153),
            Category::Image => Color32::from_rgb(245, 158, 11),
            Category::Archive => Color32::from_rgb(139, 92, 246),
            Category::Document => Color32::from_rgb(14, 165, 233),
            Category::Code => Color32::from_rgb(16, 185, 129),
            Category::Program => Color32::from_rgb(99, 102, 241),
            Category::AiModel => Color32::from_rgb(132, 204, 22),
            Category::System => Color32::from_rgb(249, 115, 22),
        }
    }
}

pub fn categorize(name: &str) -> Category {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return Category::Other;
    };
    let ext = ext.to_ascii_lowercase();
    match ext.as_str() {
        "safetensors" | "sft" | "gguf" | "ggml" | "ckpt" | "pt" | "pth" | "onnx" | "h5" | "keras" | "tflite"
        | "mlmodel" | "pte" | "nemo" | "llamafile" => Category::AiModel,
        // Hugging Face style weights: pytorch_model-00001-of-00002.bin, model.bin, …
        "bin" if is_model_bin(name) => Category::AiModel,
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "mpg" | "mpeg" | "flv" | "ts" | "m2ts" => {
            Category::Video
        }
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "wma" | "opus" | "aiff" => Category::Audio,
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp" | "heic" | "raw" | "cr2" | "nef"
        | "arw" | "dng" | "psd" | "svg" | "ico" | "avif" => Category::Image,
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "img" | "vhd" | "vhdx" | "vmdk"
        | "qcow2" | "cab" | "msi" | "msp" | "wim" | "esd" | "pak" | "vpk" => Category::Archive,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "txt" | "md" | "rtf"
        | "epub" | "csv" => Category::Document,
        "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "js" | "tsx" | "jsx" | "py" | "java" | "go" | "json"
        | "xml" | "yaml" | "yml" | "toml" | "html" | "css" | "sql" | "db" | "sqlite" | "pdb" | "rlib"
        | "rmeta" | "lib" | "obj" | "o" | "a" | "class" | "jar" | "pyc" | "node" | "map" => Category::Code,
        "exe" | "dll" | "ocx" | "msix" | "appx" | "so" | "dylib" | "bin" | "com" => Category::Program,
        "sys" | "log" | "tmp" | "temp" | "etl" | "evtx" | "dmp" | "cache" | "dat" | "bak" | "old" | "chk" => {
            Category::System
        }
        _ => Category::Other,
    }
}

fn is_model_bin(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("pytorch_model") || n.starts_with("model") || n.starts_with("tf_model") || n.starts_with("flax_model")
}
