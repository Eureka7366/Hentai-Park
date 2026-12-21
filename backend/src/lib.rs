//! 推荐流的统一后台。
//!
//! 硬性规则：视频、音频和原图永不经过后台。后台只发页面、接口数据和跳转，
//! 所有响应都从 [`egress`] 的出口检查出去。
mod article;
pub mod config;
pub mod content_policy;
pub mod crawl;
pub mod db;
pub mod egress;
pub mod hls;
pub mod host;
pub mod http;
pub mod jobs;
pub mod model;
pub mod open;
pub mod play;
pub mod probe;
pub mod recommend;
pub mod segments;
pub mod state;
pub mod store;
pub mod tags;
#[cfg(feature = "demo")]
pub mod testing;
pub mod thumbs;
pub mod urlpolicy;
pub mod vision;
pub mod web;
