# CyberRunner

一个跨平台的TJ体锻校园跑小工具，同时提供图形界面和命令行工具。

> **注意：** 请不要在社交媒体上分享本项目。项目仅用于技术交流，禁止用于违反法律与学校规定的用途。

## 使用方法

### 1. 构建 / 获取程序

从源码构建：

```bash
cargo build --release
```

构建完成后，程序位于 `target/release/cyber-runner`。

也可以直接在Release里选择对应平台的二进制可执行程序下载使用。

### 2. 获取登录Token（Authorization）

程序不负责登录，Authorization 需要自行通过抓包获取：

1. 在手机或电脑上使用抓包工具（如 Charles、Fiddler、mitmproxy 等）抓取小程序的网络请求。
2. 在应用中进行任意操作，找到相关请求。
3. 在该请求的**请求头**中找到 `Authorization`，复制它的值。

注意：

- Token 有效期为 **48 小时**，过期后需要重新抓取。
- 填写时带不带 `Bearer ` 前缀都可以，程序会自动补全。
- Token 属于个人凭证，请勿泄露给他人。

### 3. 使用图形界面

不带任何参数直接运行即可打开 GUI：

```bash
./target/release/cyber-runner
```

操作步骤：

1. 填写 `Authorization`（上一步获取的 Token）和 `loginName`（你的学号）。
2. 在右侧地图面板点击 **Fetch Venues** 获取场地列表（也可以点击 **Load Venues** 加载已有的场地 JSON 文件）。
3. 在下拉框中选择一个场地。
4. 设置 `trackKm`（路线距离）、`duration`（时长）、性别和学期等参数。
5. 勾选 **Send requests to server**。*这是一个保险，勾选后代表该软件将真正向服务器发送包体，请自行承担风险*。
6. 点击 **Get Run Count** 查询次数，或点击 **Start Replay** 开始刷锻；需要中止时点击 **Stop**。
7. 完成后，日志会输出 `Replay Finished`。

说明：

- 性别选择 `Male` 时 `resultKm` 为 `2.00`，选择 `Female` 时为 `1.60`。
- 学期、`semesterId`、`semesterName` 每次启动时会根据当前日期自动填写。
- 路线微调（`seed`、`inset m`、`shift E m` / `shift N m`、`rotation deg`）在 `Track tuning` 中，路线必须保持在场地边界之内。
- 为了安全，Authorization 和 “Send requests to server” 开关不会被保存，每次启动都需要重新填写。

### 4. 命令行工具

查看帮助：

```bash
cyber-runner --help
```

先准备变量：

```bash
export APP="./target/release/cyber-runner"
export BASE_URL="https://ty.tongji.edu.cn/msports"
export TOKEN="你的 Authorization"
export LOGIN_NAME="你的 loginName"
```

获取场地列表：

```bash
$APP fetch-venues \
  --authorization "$TOKEN" \
  --out CyberRunner/output/health_run_venues.json
```

预览（只生成数据包文件，不发送）：

```bash
$APP preview \
  --venues-json CyberRunner/output/health_run_venues.json \
  --venue-index 1 \
  --login-name "$LOGIN_NAME" \
  --authorization "$TOKEN" \
  --sex 0 \
  --track-km 2.0 \
  --duration-minutes 10
```

生成的文件位于 `CyberRunner/output/replay_packets_YYYYMMDD_HHMMSS/`。

发送完整请求（加上 `--send` 才会真正发送）：

```bash
$APP replay \
  --send \
  --base-url "$BASE_URL" \
  --venues-json CyberRunner/output/health_run_venues.json \
  --venue-index 1 \
  --login-name "$LOGIN_NAME" \
  --authorization "$TOKEN" \
  --sex 0 \
  --result-km 2.00 \
  --track-km 2.0 \
  --duration-minutes 10
```

女生 1.6 公里请使用 `--sex 1 --result-km 1.60 --track-km 1.6`。

查询次数：

```bash
$APP run-count \
  --send \
  --base-url "$BASE_URL" \
  --login-name "$LOGIN_NAME" \
  --authorization "$TOKEN"
```

回放发送过程：先写出数据包文件，再按计划时间依次发送；第一个数据包几乎立即发出，之后约每分钟一个，结束包在最后一个数据包约 6 秒后发出。

更多参数请使用 `cyber-runner <子命令> --help` 查看。

## 常见问题

- **提示未授权 / 请求失败：** Token 可能已超过 48 小时，或者复制了错误的z，请重新抓包获取或检查。
- **异常终止，或在刷锻过程中，服务端返回了非200的回应：** 一般情况下，服务器会挂起这批次刷锻请求。可以前往小程序进行手动提交。
