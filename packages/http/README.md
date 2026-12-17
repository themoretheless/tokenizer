# `http` — сверхбыстрый HTTP/1.1 + HTTP/2 + HTTP/3 (QUIC) клиент, `HttpStream`, `HttpAsyncPool`, `HttpCts` и Polly/SRE-пайплайн на Rush 0.1.0

Библиотека высокопроизводительного HTTP/1.1, HTTPS (TLS 1.3 + ALPN `"h2"`), потокового чтения, HTTP/2 (`h2c` / `h2`) и HTTP/3 поверх QUIC (`h3` / RFC 9114 + QPACK RFC 9204) клиента для Rush 0.1.0 с минимальными/нулевыми аллокациями на горячем пути:

- **Синглтон-фабрика `HttpFactory` и единый асинхронный/потоковый клиент `Http`:**
  - Одна синглтон-фабрика на приложение (`http_factory()` / `http_factory_with_ca(...)`), разделяющая keep-alive пулы, TLS/QUIC контексты и кэш протоколов по `(host, port)`.
  - Настройка через `{}` литерал `HttpOptions { ... }` без обязательного указания версии (режим в стиле C#): авто-выбор `HTTP/3 -> HTTP/2 (ALPN "h2") -> HTTP/1.1` с нулевыми лишними хендшейками (подсадка живого TLS-сокета в keep-alive пул при откате), авто-апгрейд по заголовку `Alt-Svc: h3` и политиками `http_policy_{auto,or_lower,or_higher,exact}` при едином коде (`get_async` / `post_async` / `await_any` / `await_req`, `batch_get`, `stream_get` / `stream_read` / `stream_close`).
- **Продвинутый zero-alloc пайплайн `HttpHandler` (`DelegatingHandler`-стиль на `trait HttpHandler`):**
  - Двухуровневая «луковица»: общие хендлеры на фабрике (`factory.add_handler(h)`) + хендлеры конкретного клиента (`client.add_handler(h)`), раскрутка `on_request` вперёд и `on_response` строго в обратном порядке.
  - Проброс заголовков и рерайт пути (`ctx.prepend_path`, `ctx.set_path`, `ctx.set_header`) единообразно уходит в HTTP/1.1, HTTP/2 (HPACK) и HTTP/3 (QPACK); short-circuit (`ctx.respond`, `ctx.fail`) и прозрачный replay (`401 -> refresh token -> ctx.retry(0)`).
  - 7 встроенных production-хендлеров: `HttpHeaderHandler`, `HttpBearerAuthHandler` (с ротацией токена `http_bearer_auth_set_token`), `HttpBasePathHandler`, `HttpTraceIdHandler`, `HttpMetricsHandler`, zero-alloc GET-кэш `HttpCacheHandler` и `HttpStatusGuardHandler` (`http_err_status()` = `-115`).
- **HTTP/3 поверх OpenSSL 3.5 QUIC (`Http3Conn`, RFC 9114 + QPACK RFC 9204 + RFC 9000):**
  - Один UDP/QUIC-сокетов без Head-of-Line блокировки (`io_quic_ctx`, `io_quic_dial`, control uni-stream `0x00` + `SETTINGS`, QUIC varint-кодек RFC 9000 §16).
  - Полная 99-элементная статическая таблица QPACK (RFC 9204 Appendix A) + декодер 6-bit/4-bit/3-bit строковых префиксов и Хаффмана (`h2_huffman_decode`), корректный пропуск GREASE/неизвестных фреймов и склейка multi-chunk `DATA` напрямую в `HttpExchange.resp_buf`.
  - Поддержка `HttpCts`/`HttpToken` (таймаут, ручная отмена `http_cts_cancel`, `byte_budget`, `attempt_budget`), `http3_get`, `http3_get_tok`, `http3_post_bytes_tok`, `http3_send_tok` и параллельный zero-alloc `http3_batch_get_tok`.
- **HTTP/2 мультиплексирование в одном сокете (`Http2Conn`, RFC 9113 + HPACK RFC 7541):**
  - Один TCP/TLS сокет на десятки одновременных стримов (`max_streams`), фоновый reader-fiber поверх `io_poll` / `kqueue` + потокобезопасный `tls_io_mu` для OpenSSL + `io_tls_alpn(..., "h2")` / `io_tls_proto(...)`.
  - Полный декодер HPACK: статическая таблица (61 запись), кольцевая динамическая таблица (4 KB + `dynamic table size update`), инкрементальная индексация и верифицированный префиксный декодер Хаффмана (RFC 7541 Appendix B).
  - Неблокирующая отправка (`http2_submit` / `http2_submit_get`), ожидание с `HttpCts` и `HttpExchange`-слотами (`http2_await_tok`, `http2_await_into`, `http2_await_any_into`, `http2_slot_to_exchange`), батч `http2_batch_get_tok` с fail-fast отменой (`RST_STREAM`), автоматический `WINDOW_UPDATE`, `PING`, `SETTINGS` ACK и `GOAWAY`.
- **Асинхронный zero-alloc пул воркеров (`HttpAsyncPool` — `submit` / `await` / `batch_get` с `HttpCts` и `HttpExchange`-слотами):**
  - Предзапущенный M:N пул `kqueue`-волокон (`reactor.S`, yield через `io_sleep(0)`) с плоскими аренами `req_arena`, `resp_arena` (заголовки + тело), `hdr_spans`, `slot_meta` (`24` i64 на слот): `0` аллокаций `spawn`, `HttpExchange`, `HttpCts` и буферов на горячем пути.
  - Внешний `HttpCts`/`HttpToken` (`http_async_submit_get_tok`, `http_async_submit_send_tok`, `http_async_set_cts`, `http_async_cancel_all`), распространение `io_shutdown`, `deadline_ns`, `byte_budget` и `attempt_budget` на всех активных воркеров пула.
  - Полная интеграция с `HttpExchange`-слотами за 1 блокировку (`http_async_await_into`, `http_async_await_any_into`, `http_async_slot_to_exchange`) и по-слотные аксессоры заголовков/метаданных (`http_async_header_{count,find,val_eq,copy}`, `http_async_{cancel_reason,attempts,latency_ns}`).
  - Zero-alloc скользящее окно батчей (`http_async_batch_get`, `http_async_batch_get_tok`, `http_async_batch_get_ex_tok`, `http_async_fan_out_get`) с 1 блокировкой на ответ и fail-fast отменой соседних слотов.
- **Zero-Alloc Streaming тела ответа (`HttpStream`):**
  - Почанковое чтение (`http_stream_read`) для `Content-Length`, инкрементального `Transfer-Encoding: chunked` и `EOF`-ответов через небольшой переиспользуемый `HttpExchange`, с поддержкой `HttpCts` и возвратом живого сокета в keep-alive пул в `http_stream_close`.
- **Zero-Alloc `HttpCts` / `HttpToken` (сильнее C# `CancellationTokenSource`):**
  - Разделение источника отмены `HttpCts` и read-only токена `HttpToken` (`http_cts_token`), мгновенный `io_shutdown(fd, 2)` при отмене, `http_cts_link2`, мост к нативному `CancelToken` (`http_cts_link_native`), причина отмены (`http_resp_cancel_reason`), три ресурсных бюджета (`deadline_ns`, `byte_budget`, `attempt_budget`) и `http_cts_try_reset()`.
- **C# (`IHttpClientFactory` + Polly v8) и Google SRE / Envoy:**
  - Общий `HttpClientFactory` (`Mutex<HttpPoolState>` + общий `SSL_CTX`), `conn_lifetime_ms`, `conn_idle_timeout_ms`, Bulkhead (`-112`), Token Bucket (`-111`), Retry + Backoff + Jitter + `Retry-After`, Circuit Breaker (порог и Sliding-Window Failure Ratio), Hedging & Fallback, Retry Budget (`stats[20]`), AIMD Adaptive Concurrency Limiter (`stats[21]`).
- **Go (`fasthttp` / `net/http`) и Rust (`hyper`):**
  - LIFO-выдача горячего сокета, stale keep-alive retry, zero-alloc `HttpExchange`, in-place chunked-декодер, zero-copy интеграция с `json`.

---

## Быстрый старт

### 0. Синглтон-фабрика `HttpFactory` + единый клиент `Http` (HTTP/1.1, HTTP/2 и HTTP/3 через `{}`)

```rush
// 1. Один раз на старте приложения — синглтон-фабрика
let factory = http_factory()

// 2. Настройки через {} в отдельной переменной — версию указывать не нужно!
//    Фабрика сама договорится с сервером (Alt-Svc h3 -> TLS ALPN h2 -> TLS H1.1)
let opts = HttpOptions {
    tls: 1,
    timeout_ms: 3000,
    retries: 2,
    max_streams: 16
}
// При необходимости версию и политику (как DefaultVersionPolicy в C#) можно зафиксировать:
// let opts = HttpOptions { version: 3, policy: http_policy_or_lower(), tls: 1, timeout_ms: 3000 }
// let opts = HttpOptions { version: 2, policy: http_policy_exact(), tls: 1 }

mut client = factory.client("api.example.com", 443, opts)

// 3. Неблокирующий async (0 аллокаций)
let r1 = client.get_async("/users")
let r2 = client.post_async("/orders", "{\"item\":1}")
let first = client.await_any()
if client.status() == 200 {
    let body = client.body() // или zero-copy client.body_copy(dst, 0) / client.body_eq(...)
}
client.await_req(r2)

// 4. Параллельный батч и единый zero-alloc chunked streaming (для v1, v2 и v3)
client.batch_get(paths_buf, offs, lens, count, out_meta, out_bodies)

mut chunk = u8_buf(4096)
if client.stream_get("/large-stream") == 0 {
    while true {
        let n = client.stream_read(chunk, 0, 4096)
        if n <= 0 { break }
        // обработка chunk[0 .. n]
    }
    client.stream_close()
}

client.byte_budget(1048576)
client.cancel()
client.close()
factory.close()
```

### 0b. Пайплайн `HttpHandler` (`DelegatingHandler`, рерайт пути, кэш, авто-рефреш `401`)

```rush
struct RefreshOn401 { auth: HttpBearerAuthHandler }
impl HttpHandler for RefreshOn401 {
    fn on_response(mut self, mut ctx: HttpContext) -> int {
        if ctx.status() == 401 && ctx.attempt() == 0 {
            http_bearer_auth_set_token(self.auth, "fresh-jwt-token")
            ctx.retry(0) // прозрачный повтор запроса с новым токеном
        }
        return 0
    }
}

let factory = http_factory()
mut metrics = http_metrics_handler()
factory.add_handler(metrics)
factory.add_handler(http_trace_id_handler("x-trace-id", "tr-"))

mut client = factory.client("api.example.com", 443, HttpOptions { tls: 1 })
mut auth = http_bearer_auth_handler("initial-token")
mut auth_ref = HttpBearerAuthHandler { tok_buf: auth.tok_buf, tok_len: auth.tok_len }

client.add_handler(http_base_path_handler("/api/v1"))
client.add_handler(auth)
client.add_handler(http_cache_handler(64, 5000))
client.add_handler(RefreshOn401 { auth: auth_ref })
client.add_handler(http_status_guard_handler(500))

// При 401 обновит токен и повторит; при 200 GET второй вызов возьмёт из HttpCacheHandler без сети
client.get("/profile") // уйдёт как /api/v1/profile с Bearer + x-trace-id в H1 / H2 HPACK / H3 QPACK
```

### 0c. Альтернатива с fluent-билдерами (`http_factory_builder()` и `factory.builder(...)`)

```rush
mut metrics = http_metrics_handler()
let factory = http_factory_builder()
    .max_conns(64, 64)
    .handler(metrics)
    .trace_id("x-trace-id", "app-")
    .build()

let yandex_opts = HttpOptions { tls: 1, timeout_ms: 2000, retries: 2, max_streams: 8 }
mut yandex = factory.builder("api.weather.yandex.ru", 443)
    .options(yandex_opts)
    .base_path("/v2")
    .header("X-Yandex-Weather-Key", yandex_key)
    .cache(32, 60000)
    .status_guard(400)
    .build()
```

### 1. Стандартный клиент с `HttpCts` (multi-parent `link2`, бюджеты, `TryReset`)

```rush
mut fac = http_factory_new(32, 16)
mut cfg = http_config_standard_resilience("127.0.0.1", 8080)
cfg = http_config_set_aimd(cfg, 1, 16, 2, 128, 200, 85)
let cli = http_factory_create_client(fac, cfg)
mut ex = http_exchange_new(4096, 65536, 64)

mut app_stop = http_cts_new()
mut req_cts = http_cts_new_timeout(2000)
http_cts_link(req_cts, app_stop)
http_cts_set_byte_budget(req_cts, 65536)
http_cts_set_attempt_budget(req_cts, 3)

let tok = http_cts_token(req_cts)
let rc = http_client_get_tok(cli, "/health", ex, tok)
if rc == http_ok() && http_resp_status(ex) == 200 {
    let boff = http_resp_body_off(ex)
    let blen = http_resp_body_len(ex)
    // Ответ уже лежит в ex.resp_buf[boff .. boff + blen] без копирования
}
let _ok = http_cts_try_reset(req_cts)
http_factory_close(fac)
```

### 2. Streaming больших тел (`HttpStream`)

```rush
mut ex = http_exchange_new(1024, 1024, 16)
mut stream = http_stream_open_get(cli, "/large-feed", ex)
if http_stream_is_open(stream) != 0 {
    mut chunk = u8_buf(256)
    mut n = http_stream_read(stream, chunk, 0, 256)
    while n > 0 {
        // Обработка chunk[0 .. n] без буферизации всего тела в RAM
        n = http_stream_read(stream, chunk, 0, 256)
    }
    let _c = http_stream_close(stream) // при EOF сокет возвращается в keep-alive пул
}
```

### 3. `HttpAsyncPool`: `submit` / `await_into` / `batch_get` с `HttpCts` и `HttpExchange`-слотами

```rush
let pool = http_async_pool_new(cli, 4, 16, 256, 2048, 16)
mut ex = http_exchange_new(256, 2048, 16)

mut req_cts = http_cts_new_timeout(1000)
http_cts_set_byte_budget(req_cts, 1048576)
let tok = http_cts_token(req_cts)

let s0 = http_async_submit_get_tok(pool, "/a", tok)
let s1 = http_async_submit_get_tok(pool, "/b", tok)

// Чтение в переиспользуемый HttpExchange + автоосвобождение слота за 1 блокировку:
let ready = http_async_await_any_into(pool, ex)
if ready >= 0 && http_resp_err(ex) == 0 && http_resp_status(ex) == 200 {
    let ct = http_resp_header_find(ex, "content-type")
    let blen = http_resp_body_len(ex)
}
let _rc1 = http_async_await_into(pool, s1, ex)

// Zero-alloc батч с внешним HttpToken или fail-fast (count_ff < 0):
// let oks = http_async_batch_get_ex_tok(pool, paths_buf, path_offs, path_lens, count, tok, out_meta, out_bodies)
http_async_pool_close(pool)
```

### 4. HTTP/2 (`h2c` / TLS ALPN `"h2"`) и HTTP/3 (`QUIC` / `h3`)

```rush
// HTTP/2 с HttpExchange и HttpCts:
let h2 = http2_connect("127.0.0.1", 8443, 1, tls_ctx, 32, 8192)
if http2_is_open(h2) != 0 {
    let a = http2_submit_get(h2, "/users")
    let b = http2_submit_get(h2, "/orders")
    let slot = http2_await_any_into(h2, 5000, ex) // статус + заголовки + тело -> ex
    http2_close(h2)
}

// HTTP/3 (OpenSSL 3.5 QUIC + QPACK RFC 9204):
let qctx = http3_ctx_new(3, "", "") // 3 = system CA trust store, 2 = dev insecure
let h3 = http3_connect("127.0.0.1", 8443, qctx, 4000)
if http3_is_open(h3) != 0 && http3_get_tok(h3, "/feed", ex, tok) == 0 {
    let st = http_resp_status(ex)
    let bl = http_resp_body_len(ex)
}
http3_close(h3)
http3_ctx_close(qctx)
```

### 5. Zero-copy интеграция с `json` (`derive_json!`)

`http` проектировался для прямой связки с `json`: `JsonReader` парсит тело ответа прямо из `ex.resp_buf` по смещению `[boff .. boff + blen]` без преобразования в `str` (при текстовой конкатенации подключайте `http/src/lib.r` первым из-за `use math` в строке 1).

### 6. Основные символы API

- Синглтон-фабрика, билдеры, авто-негoциация и единый клиент: `http_factory`, `http_factory_with_ca`, `http_factory_builder`, `http_options`, `http_policy_{auto,or_lower,or_higher,exact}`, `HttpOptions { ... }`, `HttpFactoryBuilder.{max_conns,ca_file,handler,header,trace_id,status_guard,build}`, `HttpFactory.{client,client_default,builder,cached_proto,clear_proto_cache,add_handler,handler_count,stats,stats_tls,reap_idle,clients_created,close}`, `HttpClientBuilder.{options,handler,base_path,header,bearer_auth,trace_id,cache,status_guard,build}`, `Http.{is_open,version,add_handler,handler_count,timeout,byte_budget,attempt_budget,cancel,reset_cancel,send_async,get_async,post_async,post_bytes_async,await_req,await_any,send,get,head,delete,post,put,post_bytes,put_bytes,batch_get,stream_get,stream_send,stream_read,stream_close,stream_total_read,status,err,cancel_reason,body,body_off,body_len,body_eq,body_copy,header,header_eq,close}`
- Пайплайн `HttpHandler` и встроенные хендлеры: `trait HttpHandler`, `HttpContext`, `http_err_status` (`-115`), `http_header_handler`, `http_bearer_auth_handler`, `http_bearer_auth_set_token`, `http_base_path_handler`, `http_trace_id_handler`, `http_metrics_{handler,total,ok_2xx,err_4xx,err_5xx,transport_err,short_circuits,avg_ns,max_ns}`, `http_cache_{handler,hits,misses,clear}`, `http_status_guard_handler`
- Коды, причины и стратегии: `http_ok`, `http_err_cancelled` (`-110`), `http_err_rate_limited` (`-111`), `http_err_bulkhead` (`-112`), `http_cancel_*`, `http_backoff_*`, `http_jitter_*`, `http_compute_retry_delay_ms`
- `HttpCts` и `HttpToken`: `http_cts_new`, `http_cts_new_timeout`, `http_cts_cancel`, `http_cts_cancel_after`, `http_cts_set_byte_budget`, `http_cts_set_attempt_budget`, `http_cts_link`, `http_cts_link2`, `http_cts_link_native`, `http_cts_try_reset`, `http_cts_token`, `http_cts_is_cancelled`, `http_cts_reason`, `http_tok_*`
- Фабрика и конфиги: `http_factory_{new,new_tls,create_client,stats,reap_idle,close}`, `http_config_{default,tls,standard_resilience,set_retry_budget,set_aimd}`, `http_client_{retry_budget,aimd_limit}`
- Запросы и ответы HTTP/1.1: `http_client_{send,get,head,delete,post_bytes,put_bytes}`, `*_ct`, `*_tok`, `http_hedge_runner_new`, `http_client_get_hedged_{ct,tok}`, `http_client_get_with_fallback_{ct,tok}`, `http_resp_*`
- Streaming (`HttpStream`): `http_stream_open_{send_tok,get_tok,get}`, `http_stream_{read,close,is_open,status,err,total_read}`
- Async pool (`HttpAsyncPool`): `http_async_pool_{new,close}`, `http_async_{set_cts,clear_cts,cancel_all}`, `http_async_submit_{send,send_tok,get,get_tok}`, `http_async_{await,await_into,await_any,await_any_into,slot_to_exchange,release}`, `http_async_{rc,status,body_len,body_eq,body_copy,header_count,header_find,header_val_eq,header_copy,cancel_reason,attempts,latency_ns}`, `http_async_{batch_get,batch_get_tok,batch_get_ex_tok,fan_out_get}`
- HTTP/2 (`Http2Conn`): `http2_{connect,is_open,is_alpn_h2,submit,submit_get,cancel_stream,await,await_tok,await_into,await_any,await_any_into,slot_to_exchange,get,batch_get_tok,close}`, `http2_slot_{status,err,body_len,body_eq,body_copy,header_find,header_copy,release}`, `h2_huffman_decode`
- HTTP/3 (`Http3Conn`): `http_proto_{h1,h2,h3}`, `h3_{varint_len,write_varint,read_varint}`, `http3_{ctx_new,ctx_close,connect,is_open,streams_served,send_tok,get,get_tok,post_bytes_tok,batch_get_tok,close}`

---

## Тесты и бенчмарк (macOS ARM64)

### Live-тесты (`tests/test.r`, `--io --threads 4` JIT и AOT ARM64 -> `0`)

Все 27 интеграционных наборов против живых loopback TCP/TLS/HTTP2/QUIC-серверов:
1–6. Keep-alive пул, `chunked` in-place + заголовки + POST + `204`, ротация `conn_lifetime_ms` + `http_factory_reap_idle`, stale keep-alive retry, backoff + CB `Open`/`Half-Open`, 4 параллельных воркера через общую фабрику.
7–12. Нативный `CancelToken` (`*_ct`), `Retry-After` + jitter, Sliding-Window Ratio Circuit Breaker, Token Bucket + Bulkhead, Hedging, Fallback.
13. **`HttpCts` (`*_tok`):** `link2` + мгновенное прерывание чтения через `io_shutdown`, `http_cts_try_reset`, `byte_budget` и `attempt_budget`.
14–15. **Retry Budget** и **AIMD Adaptive Concurrency**.
16. **Живой Loopback HTTPS (`io_tls_make`):** 5 keep-alive запросов на 1 TLS-хендшейке + мгновенная отмена по `HttpCts` (`-110`).
17. **`HttpStream`:** потоковое чтение `Content-Length` и `chunked` маленькими чанками + возврат сокета в keep-alive пул + обрыв по `HttpCts`.
18. **`HttpAsyncPool` и `fan_out`:** неблокирующие `submit`/`await` не по порядку, скользящее окно на 12 запросов поверх 8 слотов и fail-fast с отменой соседних запросов через `io_shutdown`.
19. **`Http2Conn` (`h2c`) + HPACK + Huffman:** префиксный декодер RFC 7541 Appendix B (`www.example.com`, `custom-key: custom-value`), out-of-order ответы 8 стримов, динамическая таблица HPACK, `RST_STREAM` отмена одного стрима и два чанка `DATA`.
20. **`Http2Conn` поверх TLS + ALPN `"h2"`:** `io_tls_alpn` + `io_tls_proto == "h2"` + 8 мультиплексированных стримов в одном шифрованном сокете.
21. **Zero-Alloc `HttpAsyncPool` + `HttpExchange`-слоты + `HttpCts` + `batch_get`:** `await_into`/`await_any_into` с полными заголовками в `HttpExchange`, `slot_to_exchange`, `batch_get_ex_tok` (метаданные + плотная упаковка тел), внешняя отмена `HttpCts` на `/slow` (`< 300` мс, `http_cancel_manual`) и `byte_budget` поверх батча.
22. **`Http2Conn` `HttpExchange`-слоты + `HttpCts` + `batch_get_tok`:** `await_into`/`await_any_into` с динамическими и Huffman заголовками в `HttpExchange`, отмена `http2_await_tok` через `RST_STREAM` и 12-стримовый `http2_batch_get_tok`.
23. **`Http3Conn` (OpenSSL 3.5 QUIC + QPACK RFC 9204):** статические и Huffman-заголовки, пропуск GREASE-фрейма, 2 чанка `DATA`, `POST /echo` (`201`), `http3_batch_get_tok` (16 стримов поверх 1 QUIC-соединения), ручная отмена `HttpCts` (`< 250` мс) и `byte_budget`.
24. **Синглтон `HttpFactory` + `{}` `HttpOptions` + единый фасад `Http`:** общий keep-alive пул между двумя клиентами, `HttpOptions {}` / `HttpOptions { version: ... }` / `HttpOptions { ..http_options(), version: 3, insecure: 1 }`, и единая функция `facade_exercise` (`get_async`/`await_any`/`await_req`, `post`, `batch_get`, 2-байтный `stream_get`/`stream_read`/`stream_close`, `byte_budget`) поверх HTTP/1.1, HTTP/2 (TLS ALPN `"h2"`) и HTTP/3 (QUIC).
25. **Авто-выбор протокола в стиле C# (`ALPN` + `Alt-Svc: h3` + `HttpProtoCache` + политики):** автовыбор `H2` через ALPN `"h2"` с чтением `Alt-Svc: h3=":PORT"; ma=3600` и автоматическим апгрейдом следующего клиента до `HTTP/3`; откат на `HTTP/1.1` с подсадкой живого TLS-сокета в пул за `0` лишних хендшейков; автовыбор `H3` на UDP-only QUIC порту; `http_policy_or_lower` (`3 -> 2`); `http_policy_exact` (отказ без отката).
26. **Продвинутый пайплайн `HttpHandler` (`DelegatingHandler` в HTTP/1.1, HTTP/2 HPACK и HTTP/3 QPACK):** фабричные + клиентские хендлеры в порядке луковицы, `HttpBasePathHandler` + `HttpBearerAuthHandler` + `HttpHeaderHandler` + `HttpTraceIdHandler` во всех 3 протоколах, `HttpCacheHandler` (HIT без сети), кастомный `MockReplyHandler` (`ctx.respond(202, ...)`), `RefreshOn401Handler` (прозрачный refresh токена + `ctx.retry(0)`), `HttpStatusGuardHandler` (`-115`) и счётчики `HttpMetricsHandler`.
27. **Fluent-билдеры `HttpFactoryBuilder` & `HttpClientBuilder`:** многострочная цепочка `http_factory_builder().max_conns(...).ca_file(...).handler(...).trace_id(...).build()` и `factory.builder(host, port).options(...).base_path(...).bearer_auth(...).header(...).cache(...).status_guard(...).build()` поверх HTTP/1.1 и авто-HTTPS HTTP/2 с общей фабрикой и метриками.

Дополнительно: полный 4-пакетный E2E (`http` + `json` + `uuid` + `time`) в JIT и AOT ARM64 -> `0`.

### Производительность (`bench/src/main.r`, loopback)

| Режим | JIT (`--io --threads 4`) | AOT (`clang -arch arm64 -O3`) | Соединения (`dials` / `reuses`) |
|---|---:|---:|---|
| Baseline (`Connection: close`, новый dial + буферы) | `15 053 req/s` (`66.4 us/req`) | `14 341 req/s` (`69.7 us/req`) | `1000` dials / `0` reuses |
| `http` Keep-Alive, 1 воркер, 1 `HttpExchange` | **`44 302 req/s`** (`22.5 us/req`) | **`41 376 req/s`** (`24.1 us/req`) | **`0` dials / `5000` reuses** |
| `http` Keep-Alive, 4 воркера (`spawn`, 4 сокета) | **`109 428 req/s`** (`9.1 us/req`) | **`59 239 req/s`** (`16.8 us/req`) | **`0` dials / `10000` reuses** |
| `HttpAsyncPool` (4 воркера, `await_any_into -> HttpExchange`) | `13 762 req/s` (`72.6 us/req`) | `11 884 req/s` (`84.1 us/req`) | `0` dials / `5000` reuses |
| `HttpAsyncPool` (`batch_get`, 50 батчей x 100 GET) | `10 772 req/s` (`92.8 us/req`) | `10 443 req/s` (`95.7 us/req`) | `0` dials / `5000` reuses |
| `Http2Conn` (`h2c`, 16 одновременных стримов) | **`15 847 req/s`** (`63.1 us/req`) | **`13 323 req/s`** (`75.0 us/req`) | **`1` dial / `4999` reuses** |
| `Http3Conn` (`h3`/QUIC TLS 1.3, 4 воркера x 500 стримов) | **`15 224 req/s`** (`65.6 us/req`) | **`14 986 req/s`** (`66.7 us/req`) | **`1` dial / `1999` reuses** |
