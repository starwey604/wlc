# WLC 编译器手册：从一份 `.wl` 生成 C11 节点与上位机 SDK

[Wirelink](https://github.com/starwey604/wirelink) · [工程文档总览](https://github.com/starwey604/wirelink/blob/main/docs/README.md) · [线协议规范](https://github.com/starwey604/wirelink/blob/main/docs/wire-format.md) · [驱动移植指南](https://github.com/starwey604/wirelink/blob/main/docs/porting-adapters.md)

**WLC**（Wirelink Compiler）负责校验 `.wl` 文件中的消息、RPC 和节点角色，生成**零堆分配（0 `malloc`）**的纯 C11 编解码器与强类型节点，并可一键生成 **C++20 / Python 3.10+ 客户端 SDK**。

---

## 一、 构建 WLC 与命令行速查

WLC 1.0.0 生成的 C 代码要求 Wirelink 1.x，最低为 1.0.0。详见[版本兼容性](docs/codegen-cn.md#版本兼容性)。以下命令从 WLC 仓库根目录执行，假设 Wirelink 检出在同级的 `../wirelink/`。

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"

# 1. 为下位机 MCU 生成服务端角色（不引入任何客户端符号与缓冲区）
wlc compile ../wirelink/examples/01_rpc/arm_control.wl --node arm --out-dir build/arm

# 2. 为上位机生成 Python / C++20 客户端 SDK
wlc sdk ../wirelink/examples/01_rpc/arm_control.wl --node controller --name arm_control --out-dir build/arm-sdk

# 3. 同时生成所有节点角色（用于同进程双端回环测试）
wlc compile ../wirelink/examples/01_rpc/arm_control.wl --all-nodes --out-dir build/loopback
```

### 节点选择规则与输出产物

`wlc compile` 每次生成一对 **`<stem>.h`**、**`<stem>.c`** 和一份 **`<stem>_manifest.json`**（文件名取自输入的 `.wl` 主干名，生成的 C 结构体与函数前缀取自 `node` 名）：
- **0 个 `node`**：生成纯编解码器（Codec-only）。
- **1 个 `node`**：自动选中该节点，无需传 `--node`。
- **多个 `node`**：必须显式传入 `--node <name>` 或 `--all-nodes`（两者互斥）。

| CLI 子命令 | 作用与常见用法 |
| :--- | :--- |
| `wlc compile app.wl --out-dir <dir> [--node <name> \| --all-nodes] [--previous old.wl]` | 生成一对 `.h/.c` 与 manifest（可选附加与旧版协议的兼容性检查） |
| `wlc sdk app.wl --out-dir <dir> [--node <client>] [--transport <type>]` | 生成 C++20 与 Python 客户端 SDK，支持 `udp`（默认）、`serial`、`usb_bulk` 和 `usb_ctrl` |
| `wlc validate app.wl [--previous old.wl]` | 校验语法、ID 唯一性、节点路由及可选的向后兼容演进规则 |
| `wlc plan app.wl [--node <name> \| --all-nodes]` | 打印字段编码规划、节点各方向路由及编译期计算出的帧长上限 |
| `wlc dependencies app.wl` | 输出包含所有传递 `import` 在内的 `.wl` 依赖文件路径列表 |
| `wlc --version` | 查看编译器版本 |
| `wlc inspect app.wl --all-nodes` | 查看生成代码所需的 Wirelink 版本、模块、依赖和分帧方式 |
| `wlc identity app.wl` | 输出确定性的 Schema 身份摘要 |

---

## 二、 `.wl` 语言：消息、RPC 与节点角色

<!-- [docs:calculator_schema] -->
```wl
message MoveJointRequest @id(20) {
  uint8 joint_id @id(1);
  int32 target_cdeg @id(2);
}
message MoveJointResponse @id(21) { int32 applied_cdeg @id(1); }
rpc MoveJoint(MoveJointRequest) -> MoveJointResponse;
node controller { call MoveJoint; }
node arm { serve MoveJoint; }
```
<!-- [/docs:calculator_schema] -->

- **模块化复用**：顶部的 `version 1;` 可省略；通过 `import "shared.wl";` 可跨文件复用消息、枚举和 RPC 定义。
- **必选与可选字段**：普通字段默认必选，直接对应 C 结构体中的同名成员（显式写 `required` 完全等价；线上若缺失必选字段，解码器会直接报错拒绝）。对于可选字段，在类型前加上 **`optional`**（或定长数组加上 **`optional packed`**），生成的结构体中会附带 `bool has_<field>` 标志位：

```wl
message Sample @id(10) {
  uint32 sequence @id(1);                  // 必选字段：uint32_t sequence;
  optional int32 temperature @id(2);      // 可选字段：bool has_temperature; int32_t temperature;
  packed float32 axes[3] @id(3);          // 必选定长数组：float axes[3];
  optional packed fixed32 flags[2] @id(4); // 可选定长数组：bool has_flags; uint32_t flags[2];
}
node sensor {
  framing = cobs_crc16;
  codec = positional_v1;
  send Sample;
}
```

- **有界内联变长字段**：节点路由消息中的变长字符串与字节块需声明容量上限（如 `string<31>`、`bytes<64>`），数据作为定长数组直接内嵌在生成的 C 结构体中，并提供 `<msg>_set_<field>()` 容量检查 setter。接收回调中的消息指针仅在回调期间有效；因为有界字段全部内联，只需 `*saved = *msg` 按值赋值结构体即可跨回调完整保存。

- **有界内联数组**：`repeated CanFrame frames<16> @id(1);` 生成 `size_t frames_count;` 和 `can_frame_t frames[16];`。填写前 `frames_count` 个元素即可；元素数可为 0，而 `packed float32 axes[3]` 必须恰好有 3 个元素。`repeated string<16> tags<8>` 表示最多 8 个标签、每个最多 16 个 UTF-8 字节；`bytes<M>` 同理。每个元素按普通 `repeated` 写入自己的 Tag，空数组不占载荷。仅支持 `schema_v1`；节点要求元素本身也有界。C++ SDK 使用 vector，Python SDK 使用 tuple，默认均为空。更改数组上限属于不兼容修改。

---

## 三、节点配置与默认值

| 节点配置项 | 默认值 | 可选值与适用场景 |
| :--- | :--- | :--- |
| **`framing`** | `native` | 默认面向带包边界链路（如 UDP）；UART 串口选 `cobs_crc16`；受控可靠字节流选 `length16`；需要校验长度和帧体的 SPI/DMA 块选 `length16_crc16` |
| **`codec`** | `schema_v1` | 默认 TLV 编码（支持增删 optional 字段平滑演进）；普通消息可选零 Tag 开销的 `positional_v1`（RPC 固定使用 `schema_v1`） |
| **`handlers`** | `static` | 默认直接链接同名静态 C 函数（首参为 `<node>_node_t *`）；需运行时动态传回调表时选 `dynamic`（首参为 `void *user`） |
| `rx_slots` | `2` | `2`、`4` 或 `8`；每槽各有一块接收缓冲和一条长度、序号记录 |
| `tx_reply_slots` | `3` | `1` 或 `3`；所有 `serve` 路由共用。没有 `serve` 时不分配回复缓冲或元数据 |
| `tx_msg_slots` | `1` | `1`、`2` 或 `4`；所有普通发送路由共用，只有声明 `send` 的节点才分配消息缓冲 |
| `msg_policy` | `block` | 满槽时返回背压；`overwrite` 改为替换最早排队的普通消息，不覆盖驱动仍持有的帧 |
| `tx_priority` | `fifo` | `rpc_first` 优先提交排队的 RPC 请求和回复，同类仍按入队顺序；会话控制始终优先 |
| `max_payload` | `2048` | 双向检查 4 字节规范帧头之后的字节数（1..2048）。RPC 请求和成功回复含 8 字节子头，错误回复需要 12 字节，会话控制需要 8 字节 |
| `max_route_id` | `65535` | 所有消息、RPC 请求与回复 ID 的上限（1..65535）；启用租约会话时至少为 5 |
| `rx_unit_align` | `1` | RX 槽步长向上取整到 1、32、64 或 512 字节的倍数；缓冲首地址对齐由 `WL_NODE_BUFFER_ALIGN` 决定 |
| **`timeout_ms`** | `500` | 简化调用 `<node>_call_<rpc>()` 的默认超时毫秒数（范围 `1 .. INT32_MAX`） |
| **`lease_ms`** | 不启用会话 | 指定 `1 .. INT32_MAX` 毫秒；客户端请求此租期，服务端以此为上限。双方协商后才能发消息或调用 RPC。 |
| **`session_role`** | 从 RPC 方向推断 | 只有 `call` 时为 `client`，只有 `serve` 时为 `server`；两者都有或都没有时必须显式指定。 |
| **`on_session_open`、`on_session_close`** | 静态服务端默认 `<node>_on_session_close`；其他钩子可省略 | 静态节点可指定 C 函数名；动态节点在 `<node>_handlers_t` 中传回调，不在 schema 中指定函数名。 |

串行请求或半双工链路可设置 `tx_reply_slots = 1;`。上一个回复未发送完毕时，下一个请求留在 RX 队列中，暂不调用业务处理函数。与默认配置相比，省去两条发送记录和两个回复缓冲（每槽步长为 256 B 时，仅缓冲就节省 512 B）。只有声明 `call` 的节点才有 4 条出站调用记录。

`wlc compile`、`wlc plan` 和 `wlc inspect` 的 `--tx-reply-slots`、`--tx-msg-slots`、`--msg-policy`、`--tx-priority`、`--max-payload`、`--max-route-id` 会覆盖所选节点的同名配置。例如，用 `wlc plan bus.wl --all-nodes --max-payload 8` 检查所有角色能否装入 8 字节负载。CMake 两个生成入口使用对应的大写参数，如 `TX_REPLY_SLOTS 1`。计划和生成清单仅在非默认值时列出 `tx_reply_slots`。

会话设置只在声明 `lease_ms` 时可用。例如 `node host { lease_ms = 500; call Read; }` 会生成带租约的客户端。Python SDK 的 `Udp(..., connect_timeout=0.5)` 将握手等待限制为半秒，默认 `None` 由租期决定。

在路由声明上还可以直接绑定自定义静态函数名：
- `recv Message = custom_on_msg;` / `serve Rpc = custom_on_rpc;`：自定义接收或服务钩子的 C 函数名。
- `call Rpc = custom_on_done;`：为该 RPC 绑定固定完成回调，绑定后简化调用只需传 `(self, &request)` 两个参数。

---

## 四、 生成的 C11 节点 API 速查

假设节点名为 `n`（即 `node n { ... }`）：

- **初始化**：
  - `n_bind(&node, transport)` 绑定驱动并自动分配非零实例号。持久链路可用 `n_bind_instance(&node, id, transport)` 指定实例号。
  - `n_bind_sync(&node, tx_write)` 绑定整帧同步发送函数。仅无会话的纯接收节点省略回调。同步持久链路使用 `n_bind_sync_instance(&node, id, tx_write)`。
  - `handlers = dynamic` 节点在以上函数的参数末尾追加回调表和用户指针。
- **发消息与调 RPC**：
  - `n_send_<msg>(&node, &value)`：返回 `WL_OK` 时已完成输入编码快照；在默认策略下，所有普通消息槽均忙时返回 `WL_ERR_WOULD_BLOCK`。
  - `n_call_<rpc>(&node, &request, done)`：简化调用，回调首参为 `n_node_t *`；从**下一次 `wl_node_step(&node.node, now)`** 开始计算默认超时。
  - `n_call_<rpc>_ex(&node, &request, now, timeout, done, user, &out)`：显式时间调用，回调首参为 `void *user`；从传入的 `now` 立即计时（`timeout = 0` 使用默认超时），可通过 `out` 句柄调用 `wl_node_cancel(&node.node, handle)`。
- **步进与安全关闭**：
  - `wl_node_step(&node.node, now_ms)`：由单一 Owner 传入毫秒时间戳，驱动发送、接收解码、超时与完成回调。
  - 同步模式先停止 RX 生产者。调用 `wl_node_close(&node.node, now_ms)`；若返回 `WL_ERR_WOULD_BLOCK` 或 `WL_ERR_BUSY`，继续推进关闭。成功后即可复用存储。
- **同步物理层收发入口**：
  - 传入的发送函数接收 `(&node, data, len)`，同步接受整帧或返回 `WL_ERR_WOULD_BLOCK`。外设从忙恢复时调用 `wl_node_tx_ready(&node.node)`。
  - 接收端根据 `framing` 调用 `wl_node_rx_packet(&node.node, data, len)`（`native`）或 `wl_node_rx_feed(&node.node, data, len, &consumed)`（流模式，务必按 `consumed` 移走已消费前缀、保留未消费尾部）。详见 [驱动移植指南](https://github.com/starwey604/wirelink/blob/main/docs/porting-adapters.md)。
- **编译期容量宏**：`<N>_{REQUEST,REPLY,MESSAGE,RX,TX}_FRAME_MAX`（规范帧上限）与 `<N>_{RX,TX}_WIRE_MAX`（计入流分帧后的物理帧上限）。业务发送槽按节点角色分配。

---

## 五、 CMake 集成与上位机 SDK 生成

将上面的协议保存为 `arm_control.wl`，在固件的 CMake 工程中生成服务端：

```cmake
wirelink_wlc_generate(
  TARGET arm_node
  SCHEMA "${CMAKE_CURRENT_SOURCE_DIR}/arm_control.wl"
  NODE arm)
target_link_libraries(firmware PRIVATE arm_node)
```

*(同进程双端回环将 `NODE arm` 替换为 `ALL_NODES`；配置时通过 `-DWIRELINK_WLC_EXECUTABLE=...` 指定本地 `wlc` 二进制。)*

如果 USB 设备没有空余端点，用 `--transport usb_ctrl` 生成通过 EP0 发送低频 RPC 的客户端：

```sh
wlc sdk ../wirelink/examples/01_rpc/arm_control.wl --node controller \
  --transport usb_ctrl --name arm_control --out-dir build/arm-usb-sdk
```

Zephyr 的 `FF/57/43` 接口可独立使用，也可加入复合设备，不占额外端点或 PMA。每次传输一帧 `native` 数据，默认设备帧长上限为 256 B（含 4 B 帧头）。主机安装 libusb-1.0，构建 Wirelink 时启用 `WIRELINK_BUILD_USB_CTRL_ADAPTER=ON` 和 `WIRELINK_BUILD_CPP_BINDINGS=ON`。Python 客户端用 `Client.connect(UsbCtrl())` 连接。详见 [SDK 指南](docs/sdk-cn.md)。

---

## 六、 编译器自身开发与测试

在 WLC 仓库根目录运行：

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked
```

生成 C 代码的测试会使用包含 WLC 的 Wirelink 仓库，或与 WLC 同级的 `wirelink/` 仓库。目录布局不同时，请用 `WIRELINK_SOURCE_DIR` 指定 Wirelink 源码根目录。

[ISC 许可证](LICENSE)
