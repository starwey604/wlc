# 构建与使用自持 SDK

[English](sdk.md) · [代码生成](codegen-cn.md)

从同一 `.wl` 文件生成可安装的 C++20 客户端和带类型提示的 Python 同步/异步包：

```sh
wlc sdk device.wl --node host --name device --package-version 1.0.0 --out-dir sdk
cmake -S sdk -B build/sdk -DCMAKE_PREFIX_PATH=/path/to/wirelink-install
cmake --build build/sdk --parallel
```

使用[版本兼容](codegen-cn.md#版本兼容性)的 WLC 与 Wirelink。SDK 包版本由作者指定。若有多个客户端节点须传 `--node`；无显式节点时可从顶层 `rpc` 合成客户端。生成器为目标节点生成静态处理器客户端，通过 `<node>_bind_instance` 绑定所选传输，并按调用绑定完成回调。

## 选择传输

`--transport` 可选 `udp`（默认）、`serial`、`usb_bulk`、`usb_ctrl`。串口使用 COBS/CRC16，USB bulk 使用原生帧及 512 字节对齐的 RX 槽。

`usb_ctrl` 通过 EP0 每次传输一个原生帧，无需 Bulk 对齐。主机安装 libusb-1.0，在 C++ 绑定之外启用 `WIRELINK_BUILD_USB_CTRL_ADAPTER=ON`。Python 使用 `UsbCtrl()` 自动发现接口，或用 `UsbCtrl(serial_number="...")` 选择设备。设备默认支持 256 B 整帧（含 4 B 帧头）；更大的帧需同步提高设备 MTU，上限为 512 B。

## 构建原生库或 Python wheel

安装 Wirelink 时启用 `WIRELINK_BUILD_CPP_BINDINGS=ON`。CMake 会启用 host runtime、UDP 适配器、platform 和位置无关代码。生成源码包内含已生成的 C 代码，编译无需 Rust/WLC。CMake 默认 `<NAME>_BUILD_PYTHON=OFF`，wheel 打包会自动启用；原生测试受 `BUILD_TESTING` 控制。具体包命令见生成目录 README；完整可运行 C 服务端与 Python 测试见 [Calculator 指南](https://github.com/starwey604/wirelink/blob/main/examples/06_bindings/GUIDE.md)。

CMake 根据 `generated/<name>_manifest.json` 检查已安装的 Wirelink 主版本和最低次版本。该清单与 `wlc-sdk-manifest.json` 记录的都是适配传输和处理器后的客户端节点标识。修改 WLC 内置模板后须重建编译器再重新生成。`--overwrite` 仅替换生成清单内的文件，应用测试与指南请放在生成清单之外。

## 共用原生 owner，保存结果

C 持有原子 port 存储、单对 `<name>.h/.c` 节点状态和类型化回调；C++ `Session` 排队执行 owner 命令并包装等待与传输 I/O。同步和异步调用共用 **4 个原生 call slot**；`AsyncClient` 另限制最多 **8 个未交付操作**。host 命令队列有 32 项，每批最多处理 8 条。接纳成功前完成请求快照；接纳失败不创建调用或终态回调。

`Operation<T>` 可复制，丢弃它不取消调用；自持响应与错误可跨越 client 生命周期。回调在返回前复制借用视图。C++ timeout 单位为毫秒（`1..INT32_MAX`）；Python timeout 单位为秒，向上取整到毫秒（上限 `2147483.647`），两者均计入 owner 命令排队等待时间。切勿在 owner 回调内阻塞或销毁 Session。

close 使未完成调用以 `ClosedError` 结束；显式 operation cancel 产生 `CancelledError`；asyncio task cancel 抛出 `asyncio.CancelledError` 并请求原生取消；到期抛出 `RpcTimeoutError`；业务拒绝保留有符号 `status`。Python 异常公开 `kind`、`status`、`outcome`、`os_error`、`os_message`；C++ `Error` 包含 `kind`、`completion` 与 `system_error`。本地 cancel/timeout 无法撤回远端副作用；只含 RPC 的 SDK 需由业务另行定义状态查询 RPC 处理长任务。

## Python 执行离开 owner

Python 阻塞等待会释放 GIL。`AsyncClient` 使用独立有界 completion worker 与 asyncio future；原生 owner 永不执行 Python 回调。使用 `with Client.connect(...)` 或 `async with AsyncClient.connect(...)` 确保有序 close/join。无会话客户端仅打开本地资源；配置了 `lease_ms` 的客户端会等待服务端确认租约。可用 `Udp(..., connect_timeout=0.5)` 将等待时间限制为半秒，默认 `None` 由租期决定。

业务值拥有全部 string / bytes / 嵌套消息 / packed 数组；UTF-8 bound 按字节计算，NUL 合法，未知有符号枚举与浮点 bits 保留，optional 缺失与显式空值/默认值区分明确。wheel 私有静态链接原生依赖并使用独立 nanobind domain。

客户端可组合 `call`、`send`、`recv`。每条接收路由保留最近 64 条消息，`recv_<msg>_dropped()` 统计被替换的旧消息。关闭后先读完缓冲消息，再报告 `ClosedError`；接收超时抛出 `RpcTimeoutError`。异步客户端也可通过 `async for item in client.iter_<msg>()` 读取至关闭。
