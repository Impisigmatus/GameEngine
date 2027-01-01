pub(crate) mod animation;
#[cfg(feature = "desktop")]
mod atlas;
pub(crate) mod camera2d;
pub(crate) mod feel;
#[cfg(feature = "desktop")]
pub(crate) mod lighting;
#[cfg(feature = "desktop")]
pub(crate) mod material;
pub(crate) mod parallax;
pub(crate) mod particles;
#[cfg(feature = "desktop")]
pub(crate) mod post;
#[cfg(feature = "desktop")]
pub(crate) mod sprite;
#[cfg(feature = "desktop")]
pub(crate) mod target;
#[cfg(feature = "desktop")]
pub(crate) mod text;
pub(crate) mod tilemap;

#[cfg(feature = "desktop")]
pub(crate) mod unicode_text;

#[cfg(all(test, feature = "desktop"))]
mod golden;
