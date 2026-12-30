//! Building elements: walls, doors, windows, stairs, columns, railings,
//! slabs and roofs, made of the parts they are built from at their real
//! sizes.
//!
//! Each is one mesh of several closed pieces — a door's frame and stop, its
//! stiles, rails and panels, its hinges and handles — with each face's
//! material slot set, so a door is wood with a metal handle and a window's
//! panes are glass, without a step after. Sizes are in metres; every element
//! stands on its origin (z = 0 is the floor it stands on), lies along X, and
//! faces −Y, the way it is first seen.

mod column;
mod curtain;
mod door;
mod parts;
mod pieces;
mod railing;
mod roof;
mod stairs;
mod wall;
mod window;

pub use column::{column, Column, ColumnStyle};
pub use curtain::{curtain_wall, CurtainWall, CURTAIN_SLOTS};
pub use door::{door, Door, Handle, LeafStyle, DOOR_SLOTS};
pub use pieces::Pieces;
pub use railing::{railing, Infill, Railing, RAILING_SLOTS};
pub use roof::{roof, Covering, Roof, RoofKind, ROOF_SLOTS};
pub use stairs::{
    stair_plan, stairs, stairwell, StairPlan, StairShape, Stairs, Stringers, STAIR_SLOTS,
};
pub use wall::{
    offset_outline, opening, room, signed_area, slab, slab_of, wall, wall_along, Stretch, WallTrim,
    ROOM_SLOTS, SKIRTING_THICKNESS, TRIM, WALL_SLOTS,
};
pub use window::{window, Window, WindowStyle, WINDOW_SLOTS};
