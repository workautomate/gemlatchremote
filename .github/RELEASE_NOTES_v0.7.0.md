# GemLatch v0.7.0

GemLatch v0.7.0 delivers a major performance, operability, and cross-platform upgrade focused on **Windows 10+ (`windows-x86_64`)** and **ARM64 Debian/Ubuntu LTS (`linux-aarch64`)**.

## English

- **Native Rustls HTTP/2 Connection Pool.** `BrokerClient` now uses a process-wide pooled `reqwest` client (`rustls-tls-webpki-roots` + `http2`, zero OpenSSL/CMake) instead of spawning a `curl` subprocess per HTTPS request. This removes Windows process-creation overhead and reuses persistent TLS/HTTP2 connections across Cloudflare Tunnel and LAN polling.
- **Closed-Loop Web Setup Studio & One-Line Pairing.** Run `gemlatch setup` (`127.0.0.1:3008`, loopback-only with CSRF and `Origin`/`Host` validation) to configure Chrome CDP, Cloudflare Tunnel, and Cloudflare Access Service Tokens visually, launch Chrome and verify Gemini login, tail live logs, export a single-source-of-truth `broker.toml` plus Windows/Linux service files, and copy a one-line `gemlatch config import <gemlatch1:...>` command to pair any workstation.
- **Declarative `broker.toml` & Runtime Log-Level Hot-Switch.** `gemlatch broker --config broker.toml` (or `GEMLATCH_BROKER_CONFIG`) keeps host settings declarative (`CLI > Env > broker.toml > Default`). Both the local MCP gateway (`POST /local/log-level`) and remote broker (`POST /broker/v1/log-level`) support hot-switching log levels (`off|error|warn|info|debug|trace`) without restarting.
- **Cloudflare Access Service Token Support.** Configure `cf_access_client_id` / `cf_access_client_secret` (or `GEMLATCH_CF_ACCESS_CLIENT_ID` / `GEMLATCH_CF_ACCESS_CLIENT_SECRET`) to protect your public Broker endpoint behind Cloudflare Zero Trust Access.
- **Native ARM64 Debian/Ubuntu LTS Static Binary (`linux-aarch64`).** Added `aarch64-unknown-linux-musl` static musl builds and native smoke verification to CI and release archives alongside `linux-x86_64`, `windows-x86_64`, and `macos-aarch64`.

## 简体中文

GemLatch v0.7.0 带来面向 **Windows 10+（`windows-x86_64`）** 与 **ARM64 Debian/Ubuntu LTS（`linux-aarch64`）** 的全面性能、运维与跨机配对升级。

- **原生 Rustls HTTP/2 连接池。** `BrokerClient` 不再每次 HTTPS 请求派生 `curl` 子进程，改用进程级全局复用的 `reqwest` 连接池（`rustls-tls-webpki-roots` + `http2`，纯 Rust 静态链接，无 OpenSSL 依赖），彻底消除 Windows 进程启动开销并在 Cloudflare Tunnel / 局域网轮询中复用长连接。
- **闭环可视化配置中心与单行跨机配对。** 在宿主机运行 `gemlatch setup`（仅监听 `127.0.0.1:3008`，内置随机 CSRF 与 `Origin`/`Host` 校验），可在网页端完成 Chrome CDP 与 Cloudflare Tunnel / Access Service Token 配置、一键拉起 Chrome 并校验 Gemini 登录态、查看实时日志，生成单一真相源 `broker.toml` 及 Windows/Linux 服务文件，并一键复制 `gemlatch config import <gemlatch1:...>` 到开发机完成配对。
- **声明式 `broker.toml` 与日志级别运行时热切换。** `gemlatch broker --config broker.toml`（或 `GEMLATCH_BROKER_CONFIG`）支持声明式配置（优先级 `CLI > Env > broker.toml > 默认值`）；本地网关（`POST /local/log-level`）与远端 Broker（`POST /broker/v1/log-level`）均支持免重启热切换日志级别（`off|error|warn|info|debug|trace`）。
- **原生 Cloudflare Access Service Token。** 开发机支持 `cf_access_client_id` / `cf_access_client_secret`（及对应环境变量），配合 Cloudflare Zero Trust Access 实现双重零信任防护。
- **原生 ARM64 Debian/Ubuntu LTS 静态发行包（`linux-aarch64`）。** 正式发布 `aarch64-unknown-linux-musl` 全静态二进制，解压即跑，无需宿主机 glibc 版本匹配。
