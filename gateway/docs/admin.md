# 平台管理后台

## 首次授权

部署含迁移 0034 和 0035 的服务和对应 Web 构建，确保前端服务器支持将 /admin 回退到 index.html。生产环境设置 `GATEWAY_DEV_LOGIN=false`。平台没有默认管理员，工作区所有者也不会自动获得平台权限。

1. 用用户名和密码注册专用账号。由数据库维护人员在目标库中使用 psql 执行以下查询，将用户名替换为实际值，核对账号归属和 UUID。
   ```sql
   SELECT id, username, email, disabled, platform_admin
   FROM users WHERE username = 'your_username';
   ```
2. 将下方 UUID 替换成核对后的值。语句在授权的同时撤销该账号的旧会话。若没有返回用户，请检查账号状态及密码是否已设置。
   ```sql
   WITH granted AS (
     UPDATE users SET platform_admin = true
     WHERE id = '00000000-0000-0000-0000-000000000000'
       AND password_hash IS NOT NULL AND NOT disabled
     RETURNING id, username
   ), revoked AS (
     UPDATE sessions SET revoked_at = now()
     WHERE user_id IN (SELECT id FROM granted) AND revoked_at IS NULL
   )
   SELECT * FROM granted;
   ```
3. 重新用密码登录，从侧栏进入管理后台或访问 `/admin`。开发邮箱登录无法获得管理权限。
4. 撤权时将上述语句中的 `platform_admin = true` 改为 `platform_admin = false`，按 UUID 定位并去掉密码和禁用状态条件。数据库直接操作需另行留存记录。

## 账号与流量

- 支持按用户名、显示名或邮箱搜索，每页 20 人。后台禁止修改自己及其他管理员。审计页显示最近 100 次后台变更。
- 禁用会阻止登录并撤销全部会话。恢复后需重新登录。强制退出允许用户立即重新登录。已建立的 WebSocket 每 10 秒复核会话。上述操作不会取消已运行的任务。
- 每个账号可设置最近 60 秒允许提交的轮次数，范围为 0 到 10000。0 阻止新轮次，超限返回 HTTP 429。恢复默认后使用 `GATEWAY_TURNS_PER_MINUTE`，窗口记录继续保留。入队事务提交后占用次数，即使后续执行失败。
- 同一 PostgreSQL 库上的实例共享窗口，请保持默认配置一致。这只解决限流计数共享，任务调度和沙箱分布式部署需单独配置。
- 近 30 天输入与输出 Token 来自 usage_records，用于趋势展示，与自然月额度分开计算。

## 用户配额

在用户列表中选择「管理」，填写每日 Token、每月 Token 和并发任务上限，点击「更新配额」。这三个字段一起保存，与每分钟轮次分开设置。留空表示不限，0 暂停新任务。已有用户默认不限。操作记录保留修改前后的值。

- 按用户跨工作区统计。并发计入排队及运行中的轮次，最大可设置 10000。入队和检查在同一事务中完成，共享数据库的实例按账号串行检查。
- 每日和每月均按 UTC 自然周期，合计已入账的输入和输出 Token。任一额度用尽即拒绝新请求并返回 HTTP 429。没有预扣，已经入队的任务仍会执行，模型未上报的用量无法计入，不能保证费用硬上限。
- 普通对话、总结、特殊轮次、从聊天提取记忆、手动触发计划任务均按发起人检查。自动计划任务按创建者检查，账号禁用、创建者缺失或超额时跳过本次并推进至下一个计划时间，不补跑。
