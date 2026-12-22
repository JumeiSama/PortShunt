//! 模板操作均由窗口密钥保护，不接受任意路径、代理参数或浏览器提交的绑定清单。
use super::*;

pub(super) async fn handle(
    State(ctx): State<AppContext>,
    Json(command): Json<crate::port_templates::Command>,
) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || ctx.cores.port_templates(command))
        .await
        .map_err(|_| ApiError::internal("端口模板操作中断"))?
        .map(Json)
        .map_err(ApiError::bad_request)
}
