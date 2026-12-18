# 在 ARM64 NAS 部署

镜像 `family-space:0.2.0-arm64` 含静态链接的 `family-server` 和 `family-migrate`。本地构建的镜像包使用 `docker load` 导入，无需访问外部镜像仓库。目标环境为 ARM64 Linux Docker 和本地持久文件系统。服务默认绑定宿主机回环地址 `127.0.0.1:18080`，由 NAS 上的现有 HTTPS 入口反向代理。公网侧延续 TCP 透传，TLS 私钥留在 NAS。

## 1. 创建持久卷

把 `compose.yaml` 和已校验的镜像归档放到部署目录。在 ZOS 内为服务建立独立的本地持久共享目录。确认下面的示例绝对路径与 UID、GID 对应真实专用账号。目录必须让服务账号能读写，禁止给普通家庭成员开放共享权限。先通过 ZOS 设置权限，再执行命令。不要修改整个存储池的权限。

```sh
export FAMILY_ROOT=/path/to/local/family-space
export FAMILY_UID=10001
export FAMILY_GID=10001
export FAMILY_PORT=18080
umask 077
mkdir -p "$FAMILY_ROOT/state" "$FAMILY_ROOT/media" "$FAMILY_ROOT/keys" "$FAMILY_ROOT/inbox" "$FAMILY_ROOT/reports"
docker load -i family-space-0.2.0-arm64.tar
docker compose config --quiet
docker compose run --rm admin init
docker compose up -d server
curl -fsS http://127.0.0.1:18080/health
```

只有空实例运行一次 `admin init`。已部署的实例在每次执行 Compose 时使用相同变量，可由部署目录外的环境配置管理。服务重建只更换容器。`state/` 与 `media/` 必须一起保留。`keys/` 仅给本地管理任务挂载，`inbox/` 只读，`reports/` 仅供离线任务写入。运行中的 HTTP 服务无法访问这三处目录，媒体卷对它只读。

如果 ZOS 使用图形化 Docker 管理器，按 [compose.yaml](compose.yaml) 的镜像、入口命令、只读标记、挂载和用户逐项建立。`server` 与 `admin` 使用镜像默认入口 `/family-server --root /data`。迁移任务覆盖入口为 `/family-migrate --root /data`。两个命令行工具容器不需要网络。使用新版本 Docker Compose v2；若设备不支持该配置，需按当前 ZOS 实际能力转换后再部署。

## 2. 迁移和授权

将允许迁移的媒体副本放进 `inbox/media`，本地导出的记录与评论清单放进 `inbox/notes.json`。本节的 `/inbox`、`/reports` 和 `/keys` 都是容器内路径。目录中只有图片、声音和视频时，使用 `scan --source qbb` 代替 `prepare`，不传 `--metadata`。真实字段请先对照[输入约定](../crates/family-qbb/README.md)。

```sh
docker compose run --rm migrate prepare --instance family-one --input /inbox/media --metadata /inbox/notes.json --out /reports/source-01.json
docker compose run --rm migrate check --input /inbox/media --manifest /reports/source-01.json
docker compose run --rm migrate import --input /inbox/media --manifest /reports/source-01.json
docker compose run --rm migrate list
```

用 `list` 中的集合 ID 替换变量。先核对来源、媒体数量、缺失项、评论数、受众和时间精度，再执行发布。存在未核实项时按[迁移手册](../docs/migration.md)处理。原件下载需要 `--allow-original` 单独授权，文件可能携带 GPS。下例把管理员凭据写到私有新文件，输出仅含管理用 ID。不要把凭据打印到终端或写入仓库。

```sh
collection=实际集合ID
docker compose run --rm migrate audit --collection "$collection" --gaps /reports/gaps-01.json
docker compose run --rm migrate publish --collection "$collection"
docker compose run --rm admin issue --name '管理员' --role owner --out /keys/owner
member=实际成员ID
docker compose run --rm admin grant --member "$member" --collection "$collection" --allow-original
docker compose run --rm migrate export --collection "$collection" --out /reports/export-01
```

具体角色、吊销、播放和评论接口见[服务端文档](../crates/family-server/README.md)。仅对准许看到同一批记录和留言的人授予集合权限。当前没有逐图授权，使用不同集合隔离受众。

## 3. 接入已有 TLS 入口

主机上的反代将应用域名路由到 `http://127.0.0.1:18080`，透传 `Authorization`、`Range`、`If-Range` 和 `Idempotency-Key`，关闭响应缓存和请求体日志。若 TLS 终止器也是容器，回环地址属于容器自身，应改成仅限二者加入的内部网络，代理到 `server:8080` 并移除宿主机端口映射。不要把明文后端端口发布到公网。公网入口不接触 NAS 控制台、SSH、SMB 和数据库。

升级前先停止迁移和服务，备份数据库目录及原件卷。恢复时在新目录成对挂载，复核 `health` 和逐集合 `audit`。不要在失败后再次初始化。旧版本无法识别新表时还要回退匹配的快照。数据根中保存唯一卷标，单纯拷贝镜像不能恢复数据。

## 构建与隔离验证

在配备 `aarch64-unknown-linux-musl` 标准库、可为 ARM64 musl 编译 SQLite 的 C 工具链和 Docker 的构建机上执行 `sh deploy/build-image.sh`。Docker 构建上下文只包含两个程序和 Dockerfile。镜像使用 `scratch`，不含 shell。运行 `python3 deploy/smoke.py` 会在有 Docker Compose、curl 和 Python 3 的 Linux 主机创建独立临时项目，验证两来源导入、留言、撤权和重建容器后的回读。测试不读取实际部署的 `.env` 所指向的数据卷。
