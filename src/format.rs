pub const MAGIC: &[u8; 4] = b"VZIP";
pub const FORMAT_VERSION_V4: u8 = 4;
pub const FORMAT_VERSION_V5: u8 = 5;
pub const HEADER_SIZE_V4: usize = 59;

pub const BLOCK_FLAG_RAW_STORE: u8 = 0x01;
pub const VZIP_V4_FLAG_CONTAINER_PREFLATE: u8 = 0x01;
pub const VZIP_V4_FLAG_LRM: u8 = 0x02;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VelZipHeader {
    pub version: u8,
    pub model_id: u8,
    pub flags: u8,
    pub seed: u32,
    pub original_size: u64,
    pub sha256: [u8; 32],
    pub block_size: u32,
    pub num_blocks: u32,
}

impl VelZipHeader {
    pub fn new_v4(
        model_id: u8,
        flags: u8,
        seed: u32,
        original_size: u64,
        sha256: [u8; 32],
        block_size: u32,
        num_blocks: u32,
    ) -> Self {
        Self {
            version: FORMAT_VERSION_V4,
            model_id,
            flags,
            seed,
            original_size,
            sha256,
            block_size,
            num_blocks,
        }
    }

    pub fn to_vec(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(HEADER_SIZE_V4);
        buf.extend_from_slice(MAGIC);
        buf.push(self.version);
        buf.push(self.model_id);
        buf.push(self.flags);
        buf.extend_from_slice(&self.seed.to_be_bytes());
        buf.extend_from_slice(&self.original_size.to_be_bytes());
        buf.extend_from_slice(&self.sha256);
        buf.extend_from_slice(&self.block_size.to_be_bytes());
        buf.extend_from_slice(&self.num_blocks.to_be_bytes());
        buf
    }

    pub fn from_bytes(data: &[u8]) -> Result<(Self, &[u8]), String> {
        if data.len() < HEADER_SIZE_V4 {
            return Err(format!(
                "Corrupted .vzip stream: expected at least {} header bytes, got {}",
                HEADER_SIZE_V4,
                data.len()
            ));
        }
        if &data[0..4] != MAGIC {
            return Err(format!("Invalid .vzip magic header: {:?}", &data[0..4]));
        }
        let version = data[4];
        if version != FORMAT_VERSION_V4 {
            return Err(format!(
                "Unsupported .vzip stream version: {} (expected {})",
                version, FORMAT_VERSION_V4
            ));
        }
        let model_id = data[5];
        let flags = data[6];
        let seed = u32::from_be_bytes(data[7..11].try_into().unwrap());
        let original_size = u64::from_be_bytes(data[11..19].try_into().unwrap());
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&data[19..51]);
        let block_size = u32::from_be_bytes(data[51..55].try_into().unwrap());
        let num_blocks = u32::from_be_bytes(data[55..59].try_into().unwrap());
        Ok((
            Self {
                version,
                model_id,
                flags,
                seed,
                original_size,
                sha256,
                block_size,
                num_blocks,
            },
            &data[HEADER_SIZE_V4..],
        ))
    }
}
