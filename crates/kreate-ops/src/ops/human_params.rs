//! A person's parameters. The sliders are `kreate_human`'s, by its names; a
//! test in `human` holds the two lists to each other.

use crate::OpParams;

/// The sliders by the part of the figure they shape, each part under the key
/// its name is translated by: what the Person panel's sections are.
pub const GROUPS: [(&str, &[&str]); 9] = [
    (
        "human-head",
        &[
            "head_width",
            "head_height",
            "head_depth",
            "head_back",
            "face_fullness",
            "face_age",
            "face_oval",
            "face_round",
            "face_square",
            "face_long",
            "face_heart",
            "face_pear",
            "face_diamond",
            "forehead_height",
            "forehead_depth",
            "forehead_round",
            "temples",
            "asymmetry",
        ],
    ),
    (
        "human-eyes",
        &[
            "brow_height",
            "brow_angle",
            "brow_depth",
            "eye_size",
            "eye_spacing",
            "eye_height",
            "eye_open",
            "eye_depth",
            "eye_inner_corner",
            "eye_outer_corner",
            "eyelid_fold",
            "eyelid_fold_angle",
            "eyelid_fold_round",
            "epicanthic_fold",
            "eye_bags",
        ],
    ),
    (
        "human-nose",
        &[
            "nose_length",
            "nose_width",
            "nose_depth",
            "nose_height",
            "nose_bridge",
            "nose_hump",
            "nose_curve",
            "nose_bridge_width",
            "nose_middle_width",
            "nose_base_width",
            "nose_tip_height",
            "nose_tip_width",
            "nose_base_height",
            "nose_volume",
            "nostril_width",
            "nostril_angle",
            "nostril_flare",
        ],
    ),
    (
        "human-mouth",
        &[
            "mouth_width",
            "mouth_height",
            "mouth_depth",
            "mouth_corners",
            "lip_height",
            "upper_lip_volume",
            "upper_lip_height",
            "upper_lip_width",
            "lower_lip_volume",
            "lower_lip_height",
            "lower_lip_width",
            "cupids_bow",
            "philtrum",
            "laugh_lines",
            "dimples",
        ],
    ),
    (
        "human-jaw",
        &[
            "chin_height",
            "chin_width",
            "chin_depth",
            "chin_cleft",
            "chin_point",
            "jaw_width",
            "jaw_depth",
            "jaw_drop",
            "cheekbones",
            "cheek_volume",
            "cheek_inner",
            "cheek_height",
        ],
    ),
    (
        "human-ears",
        &[
            "ear_size",
            "ear_height",
            "ear_depth",
            "ear_lobe",
            "ear_out",
            "ear_tilt",
            "ear_point",
        ],
    ),
    (
        "human-torso",
        &[
            "neck_length",
            "neck_width",
            "neck_forward",
            "double_chin",
            "shoulder_width",
            "torso_length",
            "torso_width",
            "torso_depth",
            "v_shape",
            "back_muscle",
            "waist",
            "belly",
            "hips",
        ],
    ),
    (
        "human-arms",
        &[
            "upper_arm_length",
            "forearm_length",
            "arm_fat",
            "arm_muscle",
            "shoulder_muscle",
            "hand_size",
            "finger_length",
            "finger_width",
            "finger_spread",
        ],
    ),
    (
        "human-legs",
        &[
            "thigh_length",
            "shin_length",
            "leg_fat",
            "leg_muscle",
            "knees",
            "foot_size",
            "foot_width",
        ],
    ),
];

/// The body as a whole.
pub const BODY: [&str; 12] = [
    "model",
    "individual",
    "difference",
    "gender",
    "age",
    "height",
    "weight",
    "muscle",
    "proportions",
    "african",
    "asian",
    "european",
];

/// What it is painted with.
pub const LOOK: [&str; 8] = [
    "skin_color",
    "lip_color",
    "hair_color",
    "eye_color",
    "cropped_hair",
    "eyebrows",
    "beard",
    "blush",
];

/// What comes with it.
pub const OPTIONS: [&str; 2] = ["skeleton", "expressions"];

#[derive(Clone, Debug, PartialEq, OpParams)]
pub struct AddHumanParams {
    /// What it is shaped from. `drawn`: made by hand, of any age from a baby
    /// up. `scanned`: measured from people, all of them grown, with a finer
    /// face and hands, and the only one with `individual`s.
    #[param(variants("drawn", "scanned"))]
    pub model: u32,
    /// Which person, of a scanned one: each number is somebody else, with a
    /// face and a build of their own. Zero is the middle of them all.
    #[param(max = 9999)]
    pub individual: u32,
    /// How far an individual is from the middle: nothing of their own at 0, as
    /// people differ at 1, a caricature at 2.
    #[param(min = 0.0, max = 2.0)]
    pub difference: f64,
    /// A woman's build at 0, a man's at 1, and everything between.
    #[param(min = 0.0, max = 1.0)]
    pub gender: f64,
    /// Years: a baby at 1, a child, grown at 25, old at 90. A scanned one is 18
    /// or older.
    #[param(min = 1.0, max = 90.0, step = 1.0)]
    pub age: f64,
    /// From the ground to the crown. Zero is as tall as people of that age
    /// are.
    #[param(min = 0.0, soft_max = 2.3, max = 5.0, unit = "length")]
    pub height: f64,
    /// Thin at 0, average, heavy at 1.
    #[param(min = 0.0, max = 1.0)]
    pub weight: f64,
    /// Slack at 0, average, an athlete's at 1.
    #[param(min = 0.0, max = 1.0)]
    pub muscle: f64,
    /// Uncommon at 0, a figure drawing's ideal at 1.
    #[param(min = 0.0, max = 1.0)]
    pub proportions: f64,
    /// How much of African features, as against `asian` and `european`: the
    /// three are parts of a whole, and even amounts are a mixture.
    #[param(min = 0.0, max = 1.0)]
    pub african: f64,
    /// How much of Asian features, as against the other two.
    #[param(min = 0.0, max = 1.0)]
    pub asian: f64,
    /// How much of European features, as against the other two.
    #[param(min = 0.0, max = 1.0)]
    pub european: f64,
    /// The colour of the skin.
    #[param(color)]
    pub skin_color: [f64; 3],
    /// The colour of the lips.
    #[param(color)]
    pub lip_color: [f64; 3],
    /// The colour of the hair, the brows and the beard.
    #[param(color)]
    pub hair_color: [f64; 3],
    /// The colour of the irises.
    #[param(color)]
    pub eye_color: [f64; 3],
    /// Hair cropped to the scalp, painted on: none at 0.
    #[param(min = 0.0, max = 1.0)]
    pub cropped_hair: f64,
    /// How thick the brows are, painted on.
    #[param(min = 0.0, max = 1.0)]
    pub eyebrows: f64,
    /// A shaven chin at 0, stubble, a short beard at 1.
    #[param(min = 0.0, max = 1.0)]
    pub beard: f64,
    /// How red the cheeks, the nose and the ears are.
    #[param(min = 0.0, max = 1.0)]
    pub blush: f64,
    /// Bones to pose it by: hips, spine, arms, legs, fingers and toes, named as
    /// Add Humanoid Rig names them, with the skin following them.
    pub skeleton: bool,
    /// The 52 facial expressions as shape keys, by the names face capture gives
    /// them: jawOpen, mouthSmileLeft, eyeBlinkRight.
    pub expressions: bool,
    /// The whole head, narrower or wider.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub head_width: f64,
    /// The whole head, shorter or taller.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub head_height: f64,
    /// The whole head, from front to back.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub head_depth: f64,
    /// How far the back of the head stands out.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub head_back: f64,
    /// Gaunt at one end, full at the other.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub face_fullness: f64,
    /// How old the face looks, whatever the body's age.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub face_age: f64,
    /// How oval the face is.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub face_oval: f64,
    /// How round the face is.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub face_round: f64,
    /// How square the face is: a broad jaw and forehead.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub face_square: f64,
    /// How long and straight-sided the face is.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub face_long: f64,
    /// Wide at the forehead, narrow at the chin.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub face_heart: f64,
    /// Narrow at the forehead, wide at the jaw.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub face_pear: f64,
    /// Widest at the cheekbones.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub face_diamond: f64,
    /// How high the forehead is.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub forehead_height: f64,
    /// The forehead set back or forward.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub forehead_depth: f64,
    /// How much the forehead bulges.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub forehead_round: f64,
    /// The temples, hollow or full.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub temples: f64,
    /// How unlike its two sides are. No real face is even: a little makes it a person's.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub asymmetry: f64,
    /// The brow ridge, lower or higher.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub brow_height: f64,
    /// The outer ends of the brows, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub brow_angle: f64,
    /// The brow ridge, set back or standing out.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub brow_depth: f64,
    /// Smaller or larger eyes.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_size: f64,
    /// Closer together or further apart.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_spacing: f64,
    /// Lower or higher on the face.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_height: f64,
    /// Narrower or wider open.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_open: f64,
    /// Deep-set or prominent eyes.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_depth: f64,
    /// The corners by the nose, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_inner_corner: f64,
    /// The outer corners, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_outer_corner: f64,
    /// The upper lid's crease, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eyelid_fold: f64,
    /// The crease's outer end, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eyelid_fold_angle: f64,
    /// The crease, hollow or full.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eyelid_fold_round: f64,
    /// The fold over the inner corner of the eye.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub epicanthic_fold: f64,
    /// Bags under the eyes.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub eye_bags: f64,
    /// From the bridge to the tip.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_length: f64,
    /// The whole nose, narrower or wider.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_width: f64,
    /// How far it stands out from the face.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_depth: f64,
    /// The whole nose, down or up the face.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_height: f64,
    /// How high the bridge is between the eyes.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_bridge: f64,
    /// A hump on the ridge.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_hump: f64,
    /// The ridge, scooped or arched.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_curve: f64,
    /// How wide the ridge is at the top.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_bridge_width: f64,
    /// How wide the ridge is halfway.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_middle_width: f64,
    /// How wide the ridge is above the nostrils.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_base_width: f64,
    /// The tip, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_tip_height: f64,
    /// The tip, narrower or wider.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_tip_width: f64,
    /// Where the nose meets the lip, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_base_height: f64,
    /// How fleshy the nose is.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nose_volume: f64,
    /// The wings of the nose, narrower or wider.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nostril_width: f64,
    /// The wings of the nose, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nostril_angle: f64,
    /// How flared the nostrils are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub nostril_flare: f64,
    /// Narrower or wider.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub mouth_width: f64,
    /// Lower or higher on the face.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub mouth_height: f64,
    /// Set back or standing out.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub mouth_depth: f64,
    /// The corners of the mouth, down or up.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub mouth_corners: f64,
    /// Both lips, thinner or thicker.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub lip_height: f64,
    /// How full the upper lip is.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub upper_lip_volume: f64,
    /// How tall the upper lip is.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub upper_lip_height: f64,
    /// How far the upper lip reaches to the corners.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub upper_lip_width: f64,
    /// How full the lower lip is.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub lower_lip_volume: f64,
    /// How tall the lower lip is.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub lower_lip_height: f64,
    /// How far the lower lip reaches to the corners.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub lower_lip_width: f64,
    /// The dip in the middle of the upper lip.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub cupids_bow: f64,
    /// The groove between the nose and the lip.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub philtrum: f64,
    /// The folds from the nose to the corners of the mouth.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub laugh_lines: f64,
    /// Dimples beside the mouth.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub dimples: f64,
    /// From the lower lip to the chin's end.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub chin_height: f64,
    /// A narrower or a wider chin.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub chin_width: f64,
    /// A receding or a prominent chin.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub chin_depth: f64,
    /// A cleft in the chin.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub chin_cleft: f64,
    /// How pointed the chin is.
    #[param(min = 0.0, max = 1.5, soft_max = 1.0)]
    pub chin_point: f64,
    /// The corners of the jaw, narrower or wider.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub jaw_width: f64,
    /// The whole lower jaw, back or forward.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub jaw_depth: f64,
    /// How low the corners of the jaw are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub jaw_drop: f64,
    /// How prominent the cheekbones are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub cheekbones: f64,
    /// The cheeks, hollow or full.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub cheek_volume: f64,
    /// The cheeks beside the nose, hollow or full.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub cheek_inner: f64,
    /// The cheeks, lower or higher.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub cheek_height: f64,
    /// Smaller or larger ears.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub ear_size: f64,
    /// Shorter or taller ears.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub ear_height: f64,
    /// How deep the ears are, from front to back.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub ear_depth: f64,
    /// The size of the lobes.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub ear_lobe: f64,
    /// How far the ears stand out from the head.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub ear_out: f64,
    /// The ears tilted forward or back.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub ear_tilt: f64,
    /// Rounder, or pointed as an elf's.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub ear_point: f64,
    /// A shorter or a longer neck.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub neck_length: f64,
    /// A thinner or a thicker neck.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub neck_width: f64,
    /// The neck set back or carried forward.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub neck_forward: f64,
    /// Loose skin under the chin.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub double_chin: f64,
    /// From shoulder to shoulder.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub shoulder_width: f64,
    /// From the hips to the shoulders.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub torso_length: f64,
    /// The rib cage, narrower or wider.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub torso_width: f64,
    /// The rib cage, from front to back.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub torso_depth: f64,
    /// How much wider the shoulders are than the waist.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub v_shape: f64,
    /// The muscles down the sides of the back.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub back_muscle: f64,
    /// A narrower or a wider waist.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub waist: f64,
    /// A flat stomach or a round one.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub belly: f64,
    /// Narrower or wider hips.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub hips: f64,
    /// From the shoulder to the elbow.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub upper_arm_length: f64,
    /// From the elbow to the wrist.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub forearm_length: f64,
    /// How soft the arms are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub arm_fat: f64,
    /// How muscled the arms are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub arm_muscle: f64,
    /// How muscled the shoulders are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub shoulder_muscle: f64,
    /// Smaller or larger hands.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub hand_size: f64,
    /// Shorter or longer fingers.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub finger_length: f64,
    /// Thinner or thicker fingers.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub finger_width: f64,
    /// How far apart the fingers are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub finger_spread: f64,
    /// From the hip to the knee.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub thigh_length: f64,
    /// From the knee to the ankle.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub shin_length: f64,
    /// How soft the legs are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub leg_fat: f64,
    /// How muscled the legs are.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub leg_muscle: f64,
    /// The knees, together or apart.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub knees: f64,
    /// Smaller or larger feet.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub foot_size: f64,
    /// Narrower or wider feet.
    #[param(min = -1.5, max = 1.5, soft_min = -1.0, soft_max = 1.0)]
    pub foot_width: f64,
    /// Where it stands: the ground under its hips.
    #[param(unit = "length")]
    pub location: [f64; 3],
    /// How it is turned, as Euler XYZ; unturned it faces −Y.
    #[param(unit = "angle")]
    pub rotation: [f64; 3],
}

impl Default for AddHumanParams {
    fn default() -> Self {
        Self {
            model: 0,
            individual: 0,
            difference: 1.0,
            gender: 0.5,
            age: 25.0,
            height: 0.0,
            weight: 0.5,
            muscle: 0.5,
            proportions: 0.5,
            african: 1.0,
            asian: 1.0,
            european: 1.0,
            skin_color: [0.53, 0.32, 0.225],
            lip_color: [0.42, 0.14, 0.12],
            hair_color: [0.030, 0.018, 0.012],
            eye_color: [0.13, 0.065, 0.03],
            cropped_hair: 1.0,
            eyebrows: 1.0,
            beard: 0.0,
            blush: 0.35,
            skeleton: false,
            expressions: false,
            head_width: 0.0,
            head_height: 0.0,
            head_depth: 0.0,
            head_back: 0.0,
            face_fullness: 0.0,
            face_age: 0.0,
            face_oval: 0.0,
            face_round: 0.0,
            face_square: 0.0,
            face_long: 0.0,
            face_heart: 0.0,
            face_pear: 0.0,
            face_diamond: 0.0,
            forehead_height: 0.0,
            forehead_depth: 0.0,
            forehead_round: 0.0,
            temples: 0.0,
            asymmetry: 0.0,
            brow_height: 0.0,
            brow_angle: 0.0,
            brow_depth: 0.0,
            eye_size: 0.0,
            eye_spacing: 0.0,
            eye_height: 0.0,
            eye_open: 0.0,
            eye_depth: 0.0,
            eye_inner_corner: 0.0,
            eye_outer_corner: 0.0,
            eyelid_fold: 0.0,
            eyelid_fold_angle: 0.0,
            eyelid_fold_round: 0.0,
            epicanthic_fold: 0.0,
            eye_bags: 0.0,
            nose_length: 0.0,
            nose_width: 0.0,
            nose_depth: 0.0,
            nose_height: 0.0,
            nose_bridge: 0.0,
            nose_hump: 0.0,
            nose_curve: 0.0,
            nose_bridge_width: 0.0,
            nose_middle_width: 0.0,
            nose_base_width: 0.0,
            nose_tip_height: 0.0,
            nose_tip_width: 0.0,
            nose_base_height: 0.0,
            nose_volume: 0.0,
            nostril_width: 0.0,
            nostril_angle: 0.0,
            nostril_flare: 0.0,
            mouth_width: 0.0,
            mouth_height: 0.0,
            mouth_depth: 0.0,
            mouth_corners: 0.0,
            lip_height: 0.0,
            upper_lip_volume: 0.0,
            upper_lip_height: 0.0,
            upper_lip_width: 0.0,
            lower_lip_volume: 0.0,
            lower_lip_height: 0.0,
            lower_lip_width: 0.0,
            cupids_bow: 0.0,
            philtrum: 0.0,
            laugh_lines: 0.0,
            dimples: 0.0,
            chin_height: 0.0,
            chin_width: 0.0,
            chin_depth: 0.0,
            chin_cleft: 0.0,
            chin_point: 0.0,
            jaw_width: 0.0,
            jaw_depth: 0.0,
            jaw_drop: 0.0,
            cheekbones: 0.0,
            cheek_volume: 0.0,
            cheek_inner: 0.0,
            cheek_height: 0.0,
            ear_size: 0.0,
            ear_height: 0.0,
            ear_depth: 0.0,
            ear_lobe: 0.0,
            ear_out: 0.0,
            ear_tilt: 0.0,
            ear_point: 0.0,
            neck_length: 0.0,
            neck_width: 0.0,
            neck_forward: 0.0,
            double_chin: 0.0,
            shoulder_width: 0.0,
            torso_length: 0.0,
            torso_width: 0.0,
            torso_depth: 0.0,
            v_shape: 0.0,
            back_muscle: 0.0,
            waist: 0.0,
            belly: 0.0,
            hips: 0.0,
            upper_arm_length: 0.0,
            forearm_length: 0.0,
            arm_fat: 0.0,
            arm_muscle: 0.0,
            shoulder_muscle: 0.0,
            hand_size: 0.0,
            finger_length: 0.0,
            finger_width: 0.0,
            finger_spread: 0.0,
            thigh_length: 0.0,
            shin_length: 0.0,
            leg_fat: 0.0,
            leg_muscle: 0.0,
            knees: 0.0,
            foot_size: 0.0,
            foot_width: 0.0,
            location: [0.0; 3],
            rotation: [0.0; 3],
        }
    }
}
