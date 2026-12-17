//! 数据库存取。每个函数对应一件完整的事，调用方不拼 SQL。

pub mod items;
pub mod open;
pub mod play;
pub mod probe;
pub mod sources;

use serde::Serializer;
use sqlx::types::Json;

/// 把 `Json<T>` 序列化成里面的值本身。
pub(crate) fn inner<T: serde::Serialize, S: Serializer>(
    value: &Json<T>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value.0.serialize(serializer)
}
