# 分布式执行池

一个 Gateway 配合 PostgreSQL 管理权限、队列和会话。多台可信主机主动建立 WebSocket 连接，每个节点运行一个 Docker 容器，同时处理一个轮次。当前只扩展执行节点，控制平面仍需单实例运行。

## 部署

1. 应用迁移 0039，部署对应的前后端。关闭 GATEWAY_MANAGED_MODELS，在管理后台为目标工作区创建独立执行池。记录池 UUID，将仅显示一次的执行令牌存入密钥管理系统。不要复用监控令牌。
2. 为 Gateway 配置 TLS 和 WebSocket 升级，放行 /api/v1/workers/execute/{pool}/{name}，保留 Authorization 请求头，避免日志记录该头。节点无需开放入站端口。仅本机测试允许 ws 明文连接。
3. 在每台可信 Linux 主机准备 Docker、Python 3.11+ 和与主机架构匹配的静态 Linux Codex 可执行文件。在 gateway 目录执行以下命令。

```sh
python3 -m venv .venv
.venv/bin/pip install -r deploy/worker/requirements.txt
docker build -t baize-worker:local deploy/worker
# 由服务管理器注入 WORKER_EXECUTION_TOKEN，设置 POOL_ID 为池 UUID
.venv/bin/python tools/execution_worker.py \
  --gateway wss://control.example.org --pool "$POOL_ID" --name alpha \
  --codex /opt/codex/bin/codex --config /etc/baize/config.toml \
  --network model-only --cpus 1 --memory 1g
```

提前创建示例中的 model-only 网络，通过防火墙或代理限制它只能访问所需模型服务。默认网络为 none，无法调用远程模型。配置文件可选，需要容器内 UID 1000 可读，指定节点默认模型及提供方。执行池不提供模型列表，也暂不支持绑定仓库。基础镜像仅含轻量运行环境，按任务需要预装 Git、编译器等工具。

4. 在第二台主机用同一池和不同名称 beta 启动。后台确认两个节点在线。成员刷新页面，新建对话时选择该池，同时提交两个独立会话，在任务列表核对分配和完成状态。已有会话保留原执行环境。

## 调度与恢复

- 空闲节点按创建时间领取可用任务，数据库事务跳过已锁定记录。首次领取后会话固定到节点名称，保持工作目录和上下文连续。暂停调度可阻止继续领取，维护前等在途任务结束。
- 断线时在途任务记为失败，不自动重放。重试前先检查文件或外部操作是否已完成。其他节点可领取新会话，原会话等待同名节点带原卷上线。不要在空白主机冒用原节点名称。
- 轮换或撤销执行令牌会使旧连接在下次校验后失效，可能中断任务。轮换后更新所有节点的密钥并重启进程。若节点失陷，另行撤销该节点可读的模型和连接器凭据。

## 隔离边界

节点进程需要 Docker 权限，须视为受信任的基础设施。容器以非 root 身份运行，根文件系统只读，默认限制为 1 CPU、1 GiB 内存、256 个进程。/work 使用持久卷 baize-{池 UUID}-{节点名}，停机不会清除卷。运维需另行负责备份、磁盘配额和清理。

同一节点的不同会话共享工作卷，任务可能读取同一节点的配置和文件。按信任域划分工作区、执行池和主机，不要混跑互不信任的租户。节点可接触提示词和传给运行时的连接器配置。只授予最低权限，禁止挂载宿主机 Docker 套接字或高权限密钥到任务容器。
