# BomaklC：整理浏览器收藏夹与阅读列表

[English](README.md) · [简体中文](README.zh-Hans.md)

`bsync` 是面向 macOS 的 Rust 工具，用于采集多个浏览器和配置文件中的书签、生成去重副本，并检查网站和页面是否可访问。清理结果写入新 HTML，可在复核后手动导入浏览器。

## 构建与启动

本地构建和 CI 通过 `rust-toolchain.toml` 跟随 Rust nightly。项目要求 Rust 1.100 或更高版本。

```sh
git clone https://github.com/nowaytouse/BomaklC.git
cd BomaklC
cargo build --locked --release
target/release/browser-bookmark-sync inventory
```

在 macOS 上运行 `bash packaging/macos/build-app.sh`，可在项目根目录生成 `BomaklC.app`。构建脚本使用当前 Rust 工具链，应用进行本地临时签名。开发期间也可用下面的命令启动原生窗口。

```sh
cargo run --features gpui-ui --bin bomaklc
```

## 使用原生窗口

打开项目根目录的 **BomaklC.app**。默认使用 GPUI：左侧选来源与设置，右侧复核书签。先用合成示例熟悉选择、撤销和导出，不必读取真实浏览器。默认保守调度最多并发 2 项，更温和模式最多 1 项；两者都遵守服务器要求的等待时间。应用不改变系统 DNS 或代理。

为避免丢失已有设置、批次和绿灯记忆，升级不会移动它们的存储目录。

1. 点 **导入浏览器**，先找安装位置。默认一项也不选；分别勾选某个浏览器的 **收藏夹**、**阅读列表**，再点 **导入已选来源**。只读所选类别下的配置文件。也可打开 HTML 或试用合成示例。
2. 点 **精确查重**。完整网址相同的书签会排在同一组；查询参数或片段不同不会合并，导入时也不会预先标记移除。要逐组比较，请看「文件夹」列；点同一行的 **只留这份…**（键盘：列表获得焦点后按 Enter）可预览只处理本组，不用先勾选。「上一组 / 下一组」只移动焦点，不改变勾选或导出决定。打开 **批量选择…** 后，可一键在每组勾选首次出现、随机一条、文件夹路径最短或最长的一条，也可指定一个书签文件夹。路径按字符数比较，并列或同文件夹有多条时选最先出现的；没有该文件夹的组不勾选。**反选**只切换当前重复列表的勾选。
   想保留勾选的那一份，请点 **每组只留勾选项…**；预览会列出保留、移除和跳过数量。只处理恰好勾选一条且没有其他已标记保留项的组，确认后可整批撤销。只有导出新 HTML 才会排除标记移除的条目。
3. 如需检测链接，点 **开始检测**。macOS 上的检测批次由独立进程执行。
4. 复核保留和移除项后导出新 HTML。程序核对原文件身份和保留条目，拒绝覆盖现有文件。

**批量选择来源**：可从「全选」「全不选」「仅收藏夹」「仅阅读列表」开始，再逐项微调。浏览器只勾选部分来源时会显示「部分选择」；不支持的阅读列表不会被选入。选好后仍需确认导入。

**批量选择书签**：点选或按空格可逐条勾选；按住 Shift 点击，或按 Shift＋上下键，可连续选取、缩短或反向扩展，不会丢掉另外勾选的书签。Home / End 跳至首尾。全选只影响当前列表；在查重视图不会选中隐藏书签。⌘A（其他平台 Ctrl+A）全选，加 Shift 取消选择。Esc 在书签列表取消选择，在浏览器选择页则返回，不导入。选中本身不是移除决定。

**鼠标划选，不需要按键**：在未勾选的书签上按住左键并划过多行，即可一起选中；从已勾选项开始则沿途取消。来回划过同一条不会反复切换。浏览器页从名称或图标开始会操作整行，从「收藏夹」或「阅读列表」开始则只操作这一列；其他列保持不变。

**再查一次不会把绿灯全部重测。** 从本版开始，App 在本机记住最近 24 小时有真实成功响应的完整网址。重新打开 App、重新导入或点「再查一次」时，同一网址在相同网络设置下可直接沿用；另一个页面、不同查询参数、过期结果、换代理或 DNS 都需要重新检测。网站首页的绿灯不能代替具体页面。受限、超时和失效结果不进入绿灯记忆。载入结果时会显示沿用条数；沿用不会刷新上次访问时间，也不会生成新的删除依据。各批次仍有独立的数据库和报告。

网络检测需要用户主动启动；检测结果是历史证据，不保证当前状态。

## 使用命令行

构建后可将可执行文件命名为 `bsync` 并放到 PATH 中。以下命令中的路径可按需替换。

```sh
bsync inventory
bsync export -o ./all-bookmarks.html --all-profiles -d --clean
bsync check --file ./all-bookmarks.html --slow \
  --history-db ./bookmark-health.sqlite --export-dir ./check-results
bsync health quarantine --db ./bookmark-health.sqlite \
  --output ./quarantine-selection.json
```

确认选择文件后，可从原导出 HTML 生成另一份过滤结果。

```sh
bsync health apply-quarantine --db ./bookmark-health.sqlite \
  --selection ./quarantine-selection.json --input ./all-bookmarks.html \
  --output ./bookmarks-cleaned.html --confirm
```

书签采集覆盖可读取本地存储的 Chromium 系、Gecko 系和 Safari。`--reading-list` 可额外导出 Safari 和 Chromium 的阅读列表。无法读取或在采集中变化的数据源会明确报错。

## 检查证据与隐私

- 网站可访问性和完整页面 URL 分开检查。网络暂时失败、受限内容和证据不足的链接保留待复核。
- 单次 404 或 410 不构成清理依据。失效候选需要符合条件的同日实际请求和不同校验方式，并由用户复核。
- 原始浏览器配置、密码、Cookie 和浏览历史不参与写入或导出。清理范围是用户选择的新 HTML 副本。
- 默认提供同日复用、请求节流和可追踪的历史记录。状态文件的完成仅表示该批次流程结束，采集覆盖和删除决定各自核验。

详见 [检查准确性和证据](docs/health-accuracy.md)及 [原生复核界面](docs/native-review.md)。

## 维护欢迎页与工具栏翻译

界面文案及翻译位于 [UI 文案模块](src/bomaklc_ui/copy.rs)。

```sh
cargo test --features gpui-ui
```
