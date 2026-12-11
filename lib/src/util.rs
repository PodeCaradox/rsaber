use hashbrown::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

pub struct IndexMap<T> {
    vec: Vec<T>,
    map: HashMap<T, usize>,
}

impl<T: Eq + Hash + Clone> IndexMap<T> {
    #[expect(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            vec: Vec::new(),
            map: HashMap::new(),
        }
    }

    pub fn add(&mut self, value: T) -> usize {
        let index = self.map.entry(value.clone()).or_insert_with(|| {
            let index = self.vec.len();
            self.vec.push(value);
            index
        });

        *index
    }

    #[expect(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.vec.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.vec.iter()
    }
}

pub struct MuCo<T> {
    pub mutex: Mutex<T>,
    pub cond: Condvar,
}

impl<T> MuCo<T> {
    pub fn new(data: T) -> Self {
        Self {
            mutex: Mutex::new(data),
            cond: Condvar::new(),
        }
    }
}

pub type StatsRc = Arc<Stats>;

pub struct Stats {
    // Implementation notes:
    // - The render and the UI rendering are happening on different threads,
    //   so we need to use Mutex to protect the data.
    // - To provide consistent snapshot for UI, we use two copies of the data:
    //   one for the render thread to update, and one for the UI thread to read.
    // TODO: Replace it with mailbox?
    
    inner_mutex: Mutex<StatsInner>,
    finished_mutex: Mutex<StatsInner>,
}

#[derive(Copy, Clone)]
pub struct StatsInner {
    pub comment: &'static str,
    pub fps: u32,
    pub frame_time: u32, // [us]
    pub draw_calls: u32,
    pub inst_num: u32,
    pub buf_upload: u32,
    // Profiling (shown in the HUD): CPU time of the scene update and of recording the render
    // commands, GPU time of each render pass (see RenderNodeExec::get_name), pipeline changes.
    pub cpu_update: u32, // [us]
    pub cpu_record: u32, // [us]
    pub gpu_passes: [u32; MAX_GPU_PASSES], // [us]
    pub gpu_pass_names: [&'static str; MAX_GPU_PASSES],
    pub pipeline_changes: u32,
    pub culled: u32, // Instances outside of the view (view frustum culling, not drawn).
    // Scene pass: draw calls and triangles per category (see SCENE_CATEGORIES), render size per
    // eye and MSAA sample count.
    pub scene_draws: [u32; SCENE_CATEGORIES.len()],
    pub scene_tris: [u32; SCENE_CATEGORIES.len()],
    pub render_size: [u32; 3], // width, height, samples
}

// Up to 8 measured parts: the scene can be split into several measured passes (setting
// "Szene aufgeteilt messen").
pub const MAX_GPU_PASSES: usize = 8;

// Categories of the scene pass for the performance display (see InstShaderType::get_category()).
pub const SCENE_CATEGORIES: [&str; 6] = ["Umgebung", "Glows", "Noten", "Säbel", "Wände", "UI"];

impl Stats {
    pub fn new(comment: &'static str) -> Self {
        let inner = StatsInner {
            comment,
            fps: 0,
            frame_time: 0,
            draw_calls: 0,
            inst_num: 0,
            buf_upload: 0,
            cpu_update: 0,
            cpu_record: 0,
            gpu_passes: [0; MAX_GPU_PASSES],
            gpu_pass_names: [""; MAX_GPU_PASSES],
            pipeline_changes: 0,
            culled: 0,
            scene_draws: [0; SCENE_CATEGORIES.len()],
            scene_tris: [0; SCENE_CATEGORIES.len()],
            render_size: [0; 3],
        };

        Self {
            inner_mutex: Mutex::new(inner),
            finished_mutex: Mutex::new(inner),
        }
    }

    pub fn get_inner_mut(&self) -> MutexGuard<'_, StatsInner> {
        self.inner_mutex.lock().unwrap()
    }

    pub fn finish(&self) {
        let inner = self.inner_mutex.lock().unwrap();
        let mut finished = self.finished_mutex.lock().unwrap();

        *finished = *inner;
    }

    pub fn get_inner(&self) -> StatsInner {
        *self.finished_mutex.lock().unwrap()
    }
}
