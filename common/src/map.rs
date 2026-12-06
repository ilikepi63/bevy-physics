//! Shared map placement constants.
//!
//! The client's render transform and the server's collider MUST both use these,
//! so the geometry they collide/render against is identical by construction.

/// Uniform scale applied to raw `map.glb` geometry to place it in the world.
/// At 200 the map spans ~380 x 341 m in XZ with ~37 m vertical relief, inside
/// the existing `WORLD_BOUND`.
pub const MAP_SCALE: f32 = 20.0;

/// Default asset path, relative to the workspace root (the `cargo run` cwd).
pub const MAP_PATH: &str = "fyrox-client/data/map.glb";
