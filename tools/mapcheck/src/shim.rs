// Minimal replacements for the engine modules the map parsing code depends on.

pub mod asset {
    use std::collections::HashMap;
    use std::io::{Cursor, Read};
    use std::sync::Arc;

    pub type AssetManagerRc = Arc<dyn AssetManagerTrait + Send + Sync>;
    pub type AssetFileBox = Box<dyn AssetFileTrait + Send>;
    pub type AssetResult<T> = Result<T, AssetError>;

    pub trait AssetManagerTrait {
        fn open(&self, name: &str) -> AssetResult<AssetFileBox>;
    }

    pub trait AssetFileTrait {
        fn read(&self) -> AssetResult<Box<dyn Read + Send + Sync>>;
        fn read_str(&self) -> AssetResult<String>;
    }

    #[derive(Debug)]
    pub enum AssetError {
        NotFound,
        Decode,
    }

    // Like net::songzip::AssetManager: lowercase filenames with a leading "/".
    pub struct MemAssetManager {
        content: HashMap<String, Arc<[u8]>>,
    }

    impl MemAssetManager {
        pub fn new(content: HashMap<String, Arc<[u8]>>) -> Self {
            Self {
                content,
            }
        }
    }

    impl AssetManagerTrait for MemAssetManager {
        fn open(&self, name: &str) -> AssetResult<AssetFileBox> {
            let buf = Arc::clone(self.content.get(&name.to_lowercase()).ok_or(AssetError::NotFound)?);
            Ok(Box::new(MemAssetFile(buf)))
        }
    }

    struct MemAssetFile(Arc<[u8]>);

    impl AssetFileTrait for MemAssetFile {
        fn read(&self) -> AssetResult<Box<dyn Read + Send + Sync>> {
            Ok(Box::new(Cursor::new(Arc::clone(&self.0))))
        }

        fn read_str(&self) -> AssetResult<String> {
            Ok(String::from(str::from_utf8(&self.0).map_err(|_| AssetError::Decode)?))
        }
    }
}

pub mod render {
    pub mod model {
        #[derive(Copy, Clone, Debug)]
        pub struct Color(pub [f32; 3]);

        impl Color {
            pub fn from_srgb_byte(r: u8, g: u8, b: u8) -> Self {
                let convert = |srgb: u8| {
                    let srgb: f32 = srgb as f32 / u8::MAX as f32;

                    if srgb < 0.04045 {
                        srgb * 0.0773993808
                    } else {
                        (srgb * 0.9478672986 + 0.0521327014).powf(2.4)
                    }
                };

                Self([convert(r), convert(g), convert(b)])
            }

            pub fn from_srgb_float(r: f32, g: f32, b: f32) -> Self {
                Self::from_srgb_byte((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
            }
        }
    }
}
