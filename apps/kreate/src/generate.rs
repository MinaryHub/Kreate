//! Models made by AI: a picture into a 3D model with TRELLIS.2, or words into
//! a picture with Z-Image Turbo first and then into a model — all in public
//! Hugging Face Spaces, MIT and Apache-2.0, free to call.
//!
//! BiRefNet cuts the object out of its picture. TRELLIS.2's own Space would do
//! it too, but with a model that is not free for commercial use: it is only
//! handed pictures that are cut out already. Where it cannot make a model —
//! it asks for four minutes of a graphics card at once, most of what a free
//! account has in a day — the older TRELLIS does, with half of that.
//!
//! A Space is a Gradio app, asked through its queue: upload the picture,
//! join the queue with the function's inputs, and read the answer as it
//! streams back. The function is found by its API name in the Space's own
//! configuration, so a Space that reorders its functions still answers.
//!
//! Without a token Hugging Face lends a little GPU time by address; they
//! ask for more than that at once. A free account's token — Settings ▸
//! Access Tokens, read access — raises it. It is kept as the Poly Pizza key
//! is: in the settings folder, readable by the user alone, handed to curl on
//! its standard input.

use std::io::BufRead;
use std::path::{Path, PathBuf};

/// The Space that turns a picture into a model.
const TRELLIS_2: &str = "https://microsoft-trellis-2.hf.space";
/// The one before it, for when that one does not.
const TRELLIS: &str = "https://trellis-community-trellis.hf.space";
/// The Space that cuts an object out of its picture.
const BIREFNET: &str = "https://zhengpeng7-birefnet-demo.hf.space";
/// The Space that turns words into a picture.
const ZIMAGE: &str = "https://tongyi-mai-z-image-turbo.hf.space";

/// What is asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Words describing one object.
    Text(String),
    /// A picture of one object, on a plain background or none.
    Image(PathBuf),
}

/// Where made models are kept: beside the downloaded assets.
pub fn folder() -> Option<PathBuf> {
    crate::assets::cache_root().map(|r| r.join("generated"))
}

/// Where the user's Hugging Face token is kept.
pub fn token_path() -> Option<PathBuf> {
    crate::prefs::config_dir().map(|d| d.join("huggingface-token"))
}

/// The user's Hugging Face token, when they have given one.
pub fn token() -> Option<String> {
    let token = std::fs::read_to_string(token_path()?).ok()?;
    let token = token.trim().to_string();
    (!token.is_empty()).then_some(token)
}

/// Keeps `token`, or forgets it when empty.
pub fn save_token(token: &str) -> Result<(), String> {
    let path = token_path().ok_or("no settings folder")?;
    let token = token.trim();
    if token.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    if !token.starts_with("hf_") || !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("a Hugging Face token starts with hf_".into());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, token).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Makes a model, saying how it goes to `progress` — as catalog keys, a
/// number after `|` where one goes — and the `.glb` when done, with the
/// picture it was made from beside it (same name, `.png`).
pub fn make(request: &Request, progress: &dyn Fn(String)) -> Result<PathBuf, String> {
    let dir = folder().ok_or("no cache folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let name = match request {
        Request::Text(words) => slug(words),
        Request::Image(path) => slug(&path.file_stem().unwrap_or_default().to_string_lossy()),
    };
    let base = dir.join(format!("{name}-{stamp}"));
    let picture = base.with_extension("png");
    let space = |url| Space::with_token(url, format!("kreate{stamp}"));
    match request {
        Request::Text(words) => {
            progress("asset-gen-drawing".into());
            let zimage = space(ZIMAGE);
            let prompt = format!(
                "{words}, a single object, whole and centred, plain light grey background, \
                 soft even studio light, product photograph"
            );
            let answer = zimage.run(
                "generate",
                serde_json::json!([prompt, "1024x1024 ( 1:1 )", 42, 8, 3.0, true, []]),
                progress,
            )?;
            let file = answer[0][0]["image"].clone();
            zimage.download(&file, &picture)?;
        }
        Request::Image(path) => {
            std::fs::copy(path, &picture).map_err(|e| format!("cannot read the picture: {e}"))?;
        }
    }
    let glb = base.with_extension("glb");
    let shapers = Shapers {
        cutter: space(BIREFNET),
        newer: space(TRELLIS_2),
        older: space(TRELLIS),
    };
    shapers.shape(&picture, &glb, progress)?;
    Ok(glb)
}

/// The Spaces a picture goes through to become a model.
struct Shapers {
    cutter: Space,
    newer: Space,
    older: Space,
}

impl Shapers {
    /// The object in `picture`, as a model in `glb`.
    fn shape(&self, picture: &Path, glb: &Path, progress: &dyn Fn(String)) -> Result<(), String> {
        progress("asset-gen-cutting".into());
        let cut = glb.with_extension("cut.png");
        let mut from = picture;
        let mut made = Err(String::new());
        // Without a token there is never as much time as the newer one asks.
        if self.newer.token.is_some() {
            made = self.cut_out(picture, &cut, progress).and_then(|()| {
                from = &cut;
                self.newer(&cut, glb, progress)
            });
            if let Err(why) = &made {
                tracing::warn!("TRELLIS.2 made no model: {why}");
                progress("asset-gen-older".into());
            }
        }
        if made.is_err() {
            made = self.older(from, glb, progress);
        }
        let _ = std::fs::remove_file(&cut);
        made
    }

    /// The object in `picture` by itself, transparent round it, in `dest`.
    fn cut_out(
        &self,
        picture: &Path,
        dest: &Path,
        progress: &dyn Fn(String),
    ) -> Result<(), String> {
        let mut cut = read_picture(picture)?;
        // One that is transparent already was cut out by somebody.
        if cut.pixels().all(|p| p.0[3] == 255) {
            let cut_by = |space: &Space| {
                let sent = space.upload(picture)?;
                // Its size left to the network's own, and its first weights.
                let inputs = serde_json::json!([sent, "", "BiRefNet"]);
                let made = space.run("image", inputs, progress)?;
                // The picture as it was, and cut out.
                space.download(&made[0][1], dest)
            };
            // It takes seconds, which are lent to anybody a few times a day:
            // the token goes along only when the Space says that those are
            // used up, which the window tells, and not after any other error.
            // Its time is left for the model.
            let nameless = Space::new(self.cutter.url, self.cutter.session.clone());
            cut_by(&nameless).or_else(|why| match is_used_up(&why) {
                true => cut_by(&self.cutter),
                false => Err(why),
            })?;
            cut = read_picture(dest)?;
        }
        let cut = trimmed(&cut).ok_or("nothing stands out in the picture")?;
        cut.save_with_format(dest, image::ImageFormat::Png)
            .map_err(|e| format!("cannot keep the picture: {e}"))
    }

    /// With TRELLIS.2, from a picture that is cut out.
    fn newer(&self, cut: &Path, glb: &Path, progress: &dyn Fn(String)) -> Result<(), String> {
        let space = &self.newer;
        space.run("start_session", serde_json::json!([]), progress)?;
        let sent = space.upload(cut)?;
        let ready = space.run("preprocess_image", serde_json::json!([sent]), progress)?;
        progress("asset-gen-shaping".into());
        let inputs = serde_json::json!([
            ready[0], 0, "1024", // the picture, the seed, the grid's size
            7.5, 0.7, 12, 5.0, // the rough shape: guidance, steps
            7.5, 0.5, 12, 3.0, // the fine one
            1.0, 0.0, 12, 3.0, // its materials
            100_000, 2048 // triangles, and the pictures' size
        ]);
        let made = space.run("generate_glb", inputs, progress)?;
        // A download button: its file, or what is to change on it.
        let file = Some(&made[0]["value"]).filter(|v| v.is_object());
        space.download(file.unwrap_or(&made[0]), glb)
    }

    /// With the older TRELLIS, which cuts out what is not.
    fn older(&self, picture: &Path, glb: &Path, progress: &dyn Fn(String)) -> Result<(), String> {
        let space = &self.older;
        space.run("start_session", serde_json::json!([]), progress)?;
        let sent = space.upload(picture)?;
        let ready = space.run("preprocess_image", serde_json::json!([sent]), progress)?;
        progress("asset-gen-shaping".into());
        let made = space.run(
            "generate_and_extract_glb",
            serde_json::json!([ready[0], [], 0, 7.5, 12, 3.0, 12, "stochastic", 0.95, 1024]),
            progress,
        )?;
        space.download(&made[2], glb)
    }
}

/// Whether what a Space said is that Hugging Face lends no more time. One that
/// gives no reason has not said so.
fn is_used_up(why: &str) -> bool {
    why.starts_with("the Space said: ") && why.contains("ZeroGPU")
}

/// A picture off the disk, whatever its name says it is.
fn read_picture(path: &Path) -> Result<image::RgbaImage, String> {
    let read = || image::ImageReader::open(path)?.with_guessed_format();
    let picture = read().map_err(|e| format!("cannot read the picture: {e}"))?;
    let picture = picture
        .decode()
        .map_err(|e| format!("cannot read the picture: {e}"))?;
    Ok(picture.into_rgba8())
}

/// A picture's object with little round it, no larger than TRELLIS.2 looks
/// at it: so a small thing in a large picture is seen in all its detail.
/// There is always something transparent round it, or the Space would cut it
/// out once more. None when nothing in it is there.
fn trimmed(cut: &image::RgbaImage) -> Option<image::RgbaImage> {
    const MOST: u32 = 1024;
    let (mut lo, mut hi) = ([u32::MAX; 2], [0; 2]);
    // As solid as the Space itself takes to be the object.
    for (x, y, _) in cut.enumerate_pixels().filter(|(_, _, p)| p.0[3] > 204) {
        lo = [lo[0].min(x), lo[1].min(y)];
        hi = [hi[0].max(x + 1), hi[1].max(y + 1)];
    }
    if lo[0] >= hi[0] {
        return None;
    }
    // Room for the soft edge, past the picture's own edge too.
    let room = (hi[0] - lo[0]).max(hi[1] - lo[1]) / 50 + 1;
    let (w, h) = (hi[0] - lo[0] + 2 * room, hi[1] - lo[1] + 2 * room);
    let part = image::RgbaImage::from_fn(w, h, |x, y| {
        let from = |v: u32, lo: u32| (v + lo).checked_sub(room);
        let at = from(x, lo[0]).zip(from(y, lo[1]));
        at.and_then(|(x, y)| cut.get_pixel_checked(x, y))
            .copied()
            .unwrap_or(image::Rgba([0; 4]))
    });
    if w.max(h) <= MOST {
        return Some(part);
    }
    let fit = |v: u32| (u64::from(v) * u64::from(MOST) / u64::from(w.max(h))).max(1) as u32;
    let sharp = image::imageops::FilterType::Lanczos3;
    Some(image::imageops::resize(&part, fit(w), fit(h), sharp))
}

/// A height map of `words` — skin, scales, bark — drawn by Z-Image as a
/// seamless grey picture, white high and black low; its path.
pub fn height_map(words: &str, progress: &dyn Fn(String)) -> Result<PathBuf, String> {
    let dir = folder().ok_or("no cache folder")?.join("height");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let space = Space::with_token(ZIMAGE, format!("kreate{stamp}"));
    progress("asset-gen-drawing".into());
    // Asked for as a photograph of the surface itself: a model told
    // "tileable" draws tiles, and one told "height map" draws a lit relief.
    // Kreate makes it a height map and makes it repeat.
    let prompt = format!(
        "macro photograph of {words}, the surface alone filling the whole frame edge to \
         edge, seen straight on from above, soft overhead light, evenly lit, uniform pattern, \
         no objects, no border, no frame"
    );
    let answer = space.run(
        "generate",
        serde_json::json!([prompt, "1024x1024 ( 1:1 )", 42, 8, 3.0, true, []]),
        progress,
    )?;
    let drawn = dir.join(format!("{}-{stamp}-photo.png", slug(words)));
    space.download(&answer[0][0]["image"], &drawn)?;
    let photo = image::open(&drawn).map_err(|e| format!("cannot read the picture: {e}"))?;
    let path = dir.join(format!("{}-{stamp}.png", slug(words)));
    as_height(&photo.to_luma32f())
        .save(&path)
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&drawn);
    Ok(path)
}

/// A photograph's brightness as heights: the light's broad fall across it
/// taken away, stretched to the full grey range, and its edges blended into
/// the opposite edges so it repeats without a seam.
fn as_height(photo: &image::ImageBuffer<image::Luma<f32>, Vec<f32>>) -> image::GrayImage {
    let (w, h) = photo.dimensions();
    let at = |x: u32, y: u32| photo.get_pixel(x % w, y % h).0[0];
    // The broad light: the mean over a block a sixteenth of the size.
    let block = (w.min(h) / 16).max(1);
    let (bw, bh) = (w.div_ceil(block), h.div_ceil(block));
    let mut means = vec![0f32; (bw * bh) as usize];
    for by in 0..bh {
        for bx in 0..bw {
            let (mut sum, mut count) = (0.0f32, 0.0f32);
            for y in by * block..((by + 1) * block).min(h) {
                for x in bx * block..((bx + 1) * block).min(w) {
                    sum += at(x, y);
                    count += 1.0;
                }
            }
            means[(by * bw + bx) as usize] = sum / count.max(1.0);
        }
    }
    let broad = |x: u32, y: u32| {
        // Blended between the four nearest blocks' means.
        let fx = (x as f32 / block as f32 - 0.5).clamp(0.0, (bw - 1) as f32);
        let fy = (y as f32 / block as f32 - 0.5).clamp(0.0, (bh - 1) as f32);
        let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(bw - 1), (y0 + 1).min(bh - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let m = |x: u32, y: u32| means[(y * bw + x) as usize];
        (m(x0, y0) * (1.0 - tx) + m(x1, y0) * tx) * (1.0 - ty)
            + (m(x0, y1) * (1.0 - tx) + m(x1, y1) * tx) * ty
    };
    let detail: Vec<f32> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| at(x, y) - broad(x, y))
        .collect();
    // Repeating: each pixel mixed with the one half a picture away, by a
    // weight that is one in the middle and nothing at the edges — so the
    // edges are the opposite middle, which runs on into the other side.
    let d = |x: u32, y: u32| detail[((y % h) * w + (x % w)) as usize];
    let weight = |t: f32| (std::f32::consts::PI * t).sin().max(0.0);
    let blended: Vec<f32> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            let a = weight(x as f32 / w as f32) * weight(y as f32 / h as f32);
            let b = weight(((x + w / 2) % w) as f32 / w as f32)
                * weight(((y + h / 2) % h) as f32 / h as f32);
            (d(x, y) * a + d(x + w / 2, y + h / 2) * b) / (a + b).max(1e-6)
        })
        .collect();
    // Stretched to the grey range, the few extremes clipped.
    let mut sorted = blended.clone();
    sorted.sort_by(f32::total_cmp);
    let lo = sorted[sorted.len() / 100];
    let hi = sorted[sorted.len() * 99 / 100];
    let span = (hi - lo).max(1e-6);
    image::GrayImage::from_fn(w, h, |x, y| {
        let v = ((blended[(y * w + x) as usize] - lo) / span).clamp(0.0, 1.0);
        image::Luma([(v * 255.0).round() as u8])
    })
}

/// A name for a file, from words.
pub(crate) fn slug(words: &str) -> String {
    let mut out: String = words
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|w| !w.is_empty())
        .take(6)
        .collect::<Vec<_>>()
        .join("-");
    // On a character boundary: the words may be Korean, and a byte index in
    // the middle of a syllable would panic the thread making the model.
    let mut end = out.len().min(48);
    while !out.is_char_boundary(end) {
        end -= 1;
    }
    out.truncate(end);
    if out.is_empty() {
        "model".into()
    } else {
        out
    }
}

/// One Space, asked as one visitor.
pub(crate) struct Space {
    url: &'static str,
    /// Whether it is one the user's token goes to, and the token.
    signs: bool,
    token: Option<String>,
    session: String,
}

impl Space {
    /// One that is asked without saying who asks. Somebody runs each Space,
    /// and what is sent to it is theirs to see.
    pub(crate) fn new(url: &'static str, session: String) -> Self {
        Self {
            url,
            signs: false,
            token: None,
            session,
        }
    }

    /// One that is sent the user's token, when they have given one: for the
    /// models and the pictures it was asked for.
    fn with_token(url: &'static str, session: String) -> Self {
        Self {
            signs: true,
            token: token(),
            ..Self::new(url, session)
        }
    }

    fn auth_header(&self) -> Option<String> {
        self.token.as_ref().map(|t| format!("Bearer {t}"))
    }

    fn get_text(&self, url: &str) -> Result<String, String> {
        let auth = self.auth_header();
        let headers: Vec<(&str, &str)> = auth
            .as_deref()
            .into_iter()
            .map(|a| ("Authorization", a))
            .collect();
        let bytes = crate::http::get_bytes_with_headers(
            url,
            &headers,
            std::time::Duration::from_secs(900),
            64 * 1024 * 1024,
        )
        .map_err(|e| format!("{} did not answer: {e}", self.url))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn post_json(&self, url: &str, body: &str) -> Result<String, String> {
        let auth = self.auth_header();
        let mut headers: Vec<(&str, &str)> = vec![("Content-Type", "application/json")];
        if let Some(a) = auth.as_deref() {
            headers.push(("Authorization", a));
        }
        crate::http::post_text(
            url,
            &headers,
            body.as_bytes(),
            std::time::Duration::from_secs(900),
            64 * 1024 * 1024,
        )
        .map_err(|e| format!("{} did not answer: {e}", self.url))
    }

    /// The number the Space's queue knows a function by.
    fn function(&self, api_name: &str) -> Result<u64, String> {
        let config: serde_json::Value =
            serde_json::from_str(&self.get_text(&format!("{}/config", self.url))?)
                .map_err(|e| format!("the Space's configuration: {e}"))?;
        config["dependencies"]
            .as_array()
            .and_then(|deps| {
                deps.iter()
                    .find(|d| d["api_name"] == api_name)
                    .and_then(|d| d["id"].as_u64())
            })
            .ok_or_else(|| format!("the Space has no `{api_name}` any more"))
    }

    /// A file sent to the Space, as its functions take one.
    fn upload(&self, path: &Path) -> Result<serde_json::Value, String> {
        let auth = self.auth_header();
        let headers: Vec<(&str, &str)> = auth
            .as_deref()
            .into_iter()
            .map(|a| ("Authorization", a))
            .collect();
        let answer = crate::http::post_multipart_file(
            &format!("{}/gradio_api/upload", self.url),
            &headers,
            "files",
            path,
            std::time::Duration::from_secs(300),
            64 * 1024 * 1024,
        )
        .map_err(|e| format!("{} did not answer: {e}", self.url))?;
        let paths: Vec<String> =
            serde_json::from_str(&answer).map_err(|e| format!("an upload's answer: {e}"))?;
        let remote = paths.into_iter().next().ok_or("the upload was not kept")?;
        Ok(serde_json::json!({ "path": remote, "meta": { "_type": "gradio.FileData" } }))
    }

    /// Runs a function, reading its queue until it is done; its outputs.
    pub(crate) fn run(
        &self,
        api_name: &str,
        inputs: serde_json::Value,
        progress: &dyn Fn(String),
    ) -> Result<serde_json::Value, String> {
        let index = self.function(api_name)?;
        let join = serde_json::json!({
            "data": inputs,
            "fn_index": index,
            "session_hash": self.session,
            "event_data": null,
            "trigger_id": null,
        })
        .to_string();
        self.post_json(&format!("{}/gradio_api/queue/join", self.url), &join)?;
        let auth = self.auth_header();
        let headers: Vec<(&str, &str)> = auth
            .as_deref()
            .into_iter()
            .map(|a| ("Authorization", a))
            .collect();
        let stream = crate::http::get_stream(
            &format!(
                "{}/gradio_api/queue/data?session_hash={}",
                self.url, self.session
            ),
            &headers,
            std::time::Duration::from_secs(20),
            std::time::Duration::from_secs(900),
        )?;
        let mut result = Err(format!("the Space stopped answering `{api_name}`"));
        for line in stream.lines() {
            let Ok(line) = line else { break };
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let Ok(message) = serde_json::from_str::<serde_json::Value>(data.trim()) else {
                continue;
            };
            match message["msg"].as_str() {
                Some("estimation") => {
                    if let Some(rank) = message["rank"].as_u64().filter(|r| *r > 0) {
                        progress(format!("asset-gen-queue|{rank}"));
                    }
                }
                Some("process_completed") => {
                    result = if message["success"] == true {
                        Ok(message["output"]["data"].clone())
                    } else {
                        let said = message["output"]["error"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_default();
                        Err(if !said.is_empty() {
                            format!("the Space said: {said}")
                        } else if !self.signs {
                            "Hugging Face did not lend the GPU time this needs; try again \
                             in a while"
                                .to_string()
                        } else if self.token.is_none() {
                            "Hugging Face did not lend the GPU time this needs. A free \
                             Hugging Face token raises the limit."
                                .to_string()
                        } else {
                            "the Space could not make it this time; try again in a while, \
                             or with another picture"
                                .to_string()
                        })
                    };
                    break;
                }
                _ => {}
            }
        }
        result
    }

    /// A file a function made, onto the disk.
    pub(crate) fn download(&self, file: &serde_json::Value, dest: &Path) -> Result<(), String> {
        let url = file["url"]
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                file["path"]
                    .as_str()
                    .map(|p| format!("{}/gradio_api/file={p}", self.url))
            })
            .ok_or("the Space made no file")?;
        if !url.starts_with(self.url) {
            return Err("the Space's file is somewhere else".into());
        }
        let auth = self.auth_header();
        let headers: Vec<(&str, &str)> = auth
            .as_deref()
            .into_iter()
            .map(|a| ("Authorization", a))
            .collect();
        crate::http::download_to_file_with_headers(&url, &headers, dest, 536_870_912)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_a_space_that_is_to_have_it_gets_the_token() {
        let space = Space::new("https://x", "1".into());
        assert!(space.auth_header().is_none());
        let signed = Space {
            token: Some("hf_x".into()),
            ..Space::with_token("https://x", "1".into())
        };
        assert_eq!(signed.auth_header().as_deref(), Some("Bearer hf_x"));
    }

    /// A Space on this computer: what each of its functions answers, by name,
    /// `None` for one that says no. What was asked of it, with its inputs, is
    /// written down.
    struct StandIn {
        space: Space,
        asked: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    }

    fn stand_in(token: bool, answers: Vec<(&'static str, Option<serde_json::Value>)>) -> StandIn {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut lines = std::io::BufReader::new(stream.try_clone().unwrap());
                let (mut path, mut length, mut signed) = (String::new(), 0, false);
                loop {
                    let mut line = String::new();
                    if lines.read_line(&mut line).unwrap_or(0) < 3 {
                        break;
                    }
                    let line = line.trim().to_ascii_lowercase();
                    if path.is_empty() {
                        path = line.split(' ').nth(1).unwrap_or_default().to_string();
                    } else if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    } else if line == "authorization: bearer hf_x" {
                        signed = true;
                    }
                }
                let mut body = vec![0; length];
                lines.read_exact(&mut body).unwrap();
                let mut heard = heard.lock().unwrap();
                let said = match path.split('?').next().unwrap() {
                    "/config" => {
                        let all = answers.iter().enumerate();
                        let all = all.map(|(i, (n, _))| json!({ "id": i, "api_name": n }));
                        json!({ "dependencies": all.collect::<Vec<_>>() }).to_string()
                    }
                    "/gradio_api/upload" => {
                        // The picture that was sent, out of its form.
                        let png = body.windows(4).position(|w| w == b"\x89PNG").unwrap();
                        let picture = image::load_from_memory(&body[png..]).unwrap();
                        let size = json!([picture.width(), picture.height()]);
                        let name = if signed { "signed upload" } else { "upload" };
                        heard.push((name.into(), size));
                        json!(["/tmp/sent.png"]).to_string()
                    }
                    "/gradio_api/queue/join" => {
                        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let name = answers[body["fn_index"].as_u64().unwrap() as usize].0;
                        heard.push((name.into(), body["data"].clone()));
                        json!({ "event_id": "1" }).to_string()
                    }
                    "/gradio_api/queue/data" => {
                        let last = &heard.last().unwrap().0;
                        let (_, answer) = answers.iter().find(|(n, _)| n == last).unwrap();
                        // The cutter gives a reason, the others none.
                        let used_up = "You have exceeded your ZeroGPU runs limit.";
                        let why = (last == "image" && answer.is_none()).then_some(used_up);
                        let done = json!({
                            "msg": "process_completed",
                            "success": answer.is_some(),
                            "output": { "data": answer, "error": why },
                        });
                        format!("data: {done}\n\n")
                    }
                    // A file it made.
                    file => {
                        let file = file.strip_prefix("/gradio_api/file=/tmp/").unwrap();
                        if file == "cut.png" {
                            let mut png = std::io::Cursor::new(Vec::new());
                            let cut = pictured(2000, 900, true);
                            cut.write_to(&mut png, image::ImageFormat::Png).unwrap();
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                png.get_ref().len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(png.get_ref());
                            continue;
                        }
                        file.to_string()
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}",
                    said.len()
                );
            }
        });
        let space = Space {
            token: token.then(|| "hf_x".to_string()),
            signs: true,
            ..Space::new(at.leak(), "test".into())
        };
        StandIn { space, asked }
    }

    /// Grey with a red board in its middle, or the board alone.
    fn pictured(w: u32, h: u32, alone: bool) -> image::RgbaImage {
        image::RgbaImage::from_fn(w, h, |x, y| {
            let inside = |v: u32, all: u32| v >= all / 4 && v < all * 3 / 4;
            match (inside(x, w) && inside(y, h), alone) {
                (true, _) => image::Rgba([200, 30, 30, 255]),
                (false, true) => image::Rgba([0; 4]),
                (false, false) => image::Rgba([200, 200, 200, 255]),
            }
        })
    }

    /// Makes a model of a picture with three Spaces of this computer, and
    /// tells what the model is, what was asked of each and what was said.
    fn shaped(
        alone: bool,
        token: bool,
        cuts: bool,
        newer: bool,
        older: bool,
    ) -> (Result<String, String>, [Vec<String>; 3], Vec<String>) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kreate-shaped-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| json!({ "path": format!("/tmp/{name}"), "url": null });
        let cutter = stand_in(
            token,
            vec![
                ("load_example", None),
                (
                    "image",
                    cuts.then(|| json!([[file("whole.png"), file("cut.png")]])),
                ),
            ],
        );
        let newer = stand_in(
            token,
            vec![
                ("start_session", Some(json!([]))),
                ("preprocess_image", Some(json!([file("ready.png")]))),
                (
                    "generate_glb",
                    newer.then(|| json!([{ "__type__": "update", "value": file("newer.glb") }])),
                ),
            ],
        );
        let older = stand_in(
            token,
            vec![
                ("start_session", Some(json!([]))),
                ("preprocess_image", Some(json!([file("ready.png")]))),
                (
                    "generate_and_extract_glb",
                    older.then(|| json!([{}, "a.mp4", file("older.glb"), file("older.glb")])),
                ),
            ],
        );
        let asked = [&cutter, &newer, &older].map(|s| Arc::clone(&s.asked));
        let shapers = Shapers {
            cutter: cutter.space,
            newer: newer.space,
            older: older.space,
        };
        let (picture, glb) = (dir.join("a.png"), dir.join("a.glb"));
        pictured(2000, 900, alone).save(&picture).unwrap();
        let said = Mutex::new(Vec::new());
        let made = shapers
            .shape(&picture, &glb, &|s| said.lock().unwrap().push(s))
            .map(|()| std::fs::read_to_string(&glb).unwrap());
        // Nothing is left over but the picture and the model.
        let left = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(left, 1 + usize::from(made.is_ok()));
        let _ = std::fs::remove_dir_all(&dir);
        let asked = asked.map(|a| {
            let a = a.lock().unwrap();
            a.iter()
                .map(|(name, with)| match name.as_str() {
                    "upload" | "signed upload" => format!("{name} {with}"),
                    _ => name.clone(),
                })
                .collect()
        });
        (made, asked, said.into_inner().unwrap())
    }

    #[test]
    fn a_picture_is_cut_out_and_shaped_by_the_newer_one() {
        let (made, [cutter, newer, older], said) = shaped(false, true, true, true, true);
        assert_eq!(made.unwrap(), "newer.glb");
        assert_eq!(cutter, ["upload [2000,900]", "image"], "without the token");
        // The object alone, as large as it is looked at.
        let all = [
            "start_session",
            "signed upload [1024,483]",
            "preprocess_image",
            "generate_glb",
        ];
        assert_eq!(newer, all);
        assert!(older.is_empty());
        assert_eq!(said, ["asset-gen-cutting", "asset-gen-shaping"]);
        // One that comes cut out is not sent to be.
        let (made, [cutter, ..], _) = shaped(true, true, false, true, false);
        assert_eq!(made.unwrap(), "newer.glb");
        assert!(cutter.is_empty());
    }

    #[test]
    fn the_older_one_makes_it_when_the_newer_one_does_not() {
        let (made, [_, newer, older], said) = shaped(false, true, true, false, true);
        assert_eq!(made.unwrap(), "older.glb");
        assert_eq!(newer.last().unwrap(), "generate_glb");
        assert_eq!(older[1], "signed upload [1024,483]", "cut out already");
        let all = ["cutting", "shaping", "older", "shaping"].map(|s| format!("asset-gen-{s}"));
        assert_eq!(said, all);
        // Not cut out: the newer one's Space is not to do it.
        let (made, [cutter, newer, older], _) = shaped(false, true, false, true, true);
        assert_eq!(made.unwrap(), "older.glb");
        let (nameless, signed) = ("upload [2000,900]", "signed upload [2000,900]");
        // Not for anything else that goes wrong.
        let other = [
            "the Space said: no such picture",
            "Hugging Face did not lend the GPU time this needs; try again in a while",
        ];
        assert!(!other.iter().any(|why| is_used_up(why)));
        assert_eq!(cutter, [nameless, "image", signed, "image"]);
        assert!(newer.is_empty());
        assert_eq!(older[1], signed);
        // Without a token only the older one is asked, and says what helps.
        let (made, [cutter, newer, _], _) = shaped(false, false, true, true, false);
        assert!(made.unwrap_err().contains("token raises the limit"));
        assert!(cutter.is_empty() && newer.is_empty());
    }

    #[test]
    fn an_object_is_trimmed_out_of_its_picture() {
        let small = trimmed(&pictured(200, 400, true)).unwrap();
        assert_eq!(small.dimensions(), (110, 210));
        assert_eq!(small.get_pixel(55, 105).0, [200, 30, 30, 255]);
        assert!(trimmed(&image::RgbaImage::new(64, 64)).is_none());
        let whole = image::RgbaImage::from_pixel(3000, 1500, image::Rgba([9, 9, 9, 255]));
        let whole = trimmed(&whole).unwrap();
        assert_eq!(whole.dimensions(), (1024, 532));
        assert_eq!(whole.get_pixel(0, 0).0[3], 0);
        assert_eq!(whole.get_pixel(512, 266).0, [9, 9, 9, 255]);
    }

    #[test]
    fn a_name_is_made_of_the_words() {
        assert_eq!(slug("a small wooden chair!"), "a-small-wooden-chair");
        assert_eq!(slug("나무 의자"), "나무-의자");
        assert_eq!(slug("///"), "model");
        assert!(slug(&"long ".repeat(40)).len() <= 48);
        // 49 bytes, the 48th inside the last syllable: cut short, not a panic.
        assert_eq!(
            slug("x가나다라마바사아자차카타파하가나"),
            "x가나다라마바사아자차카타파하가"
        );
    }

    /// Against the real Spaces: `cargo test -p kreate --lib generate -- --ignored`.
    #[test]
    #[ignore = "asks Hugging Face, over the network"]
    fn words_become_a_model() {
        let made = make(&Request::Text("a small wooden chair".into()), &|s| {
            eprintln!("  {s}")
        });
        eprintln!("{made:?}");
        let picture = folder().and_then(|d| {
            std::fs::read_dir(d)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|e| e == "png"))
        });
        assert!(picture.is_some(), "the picture was drawn");
    }

    /// Against the real Space: `cargo test -p kreate --lib height -- --ignored`.
    #[test]
    #[ignore = "asks Hugging Face, over the network"]
    fn words_become_a_height_map() {
        let path = height_map("reptile scales", &|s| eprintln!("  {s}")).expect("drawn");
        let image = image::open(&path).expect("a picture");
        eprintln!("{} {}x{}", path.display(), image.width(), image.height());
        assert!(image.width() >= 512);
    }

    /// A photo lit from one side, with a fine pattern: the height keeps the
    /// pattern, loses the light, and runs on from one edge into the other.
    #[test]
    fn a_photo_becomes_a_level_repeating_height() {
        let photo = image::ImageBuffer::from_fn(256, 256, |x, y| {
            let light = x as f32 / 256.0 * 0.6;
            let pattern = if (x / 8 + y / 8) % 2 == 0 { 0.2 } else { 0.0 };
            image::Luma([light + pattern])
        });
        let height = as_height(&photo);
        let mean = |x0: u32, x1: u32| {
            let mut sum = 0.0;
            for y in 0..256 {
                for x in x0..x1 {
                    sum += height.get_pixel(x, y).0[0] as f64;
                }
            }
            sum / (256.0 * (x1 - x0) as f64)
        };
        // The light's slope is gone: left and right are alike on average.
        assert!(
            (mean(0, 64) - mean(192, 256)).abs() < 25.0,
            "{} {}",
            mean(0, 64),
            mean(192, 256)
        );
        // It repeats: the last column runs on into the first.
        let jump: f64 = (0..256)
            .map(|y| {
                (height.get_pixel(255, y).0[0] as f64 - height.get_pixel(0, y).0[0] as f64).abs()
            })
            .sum::<f64>()
            / 256.0;
        let step: f64 = (0..256)
            .map(|y| {
                (height.get_pixel(128, y).0[0] as f64 - height.get_pixel(127, y).0[0] as f64).abs()
            })
            .sum::<f64>()
            / 256.0;
        assert!(jump <= step + 20.0, "edge {jump} against inside {step}");
    }
}
