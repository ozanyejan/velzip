pub mod bwt;
pub mod engine;

pub const MODEL_ID_STANDARD: u8 = 15;

pub fn model_id_from_name(name: &str) -> Result<u8, String> {
    match name {
        "velzip" | "standard" | "default" => Ok(MODEL_ID_STANDARD),
        _ => Err(format!("Unsupported compression engine '{}'", name)),
    }
}

pub fn model_name_from_id(model_id: u8) -> &'static str {
    match model_id {
        MODEL_ID_STANDARD => "velzip",
        _ => "unknown",
    }
}
