// Declarative TOML/INI configuration, drop-in plugin registry, profiles, hooks, custom defect rules, and template expansion.

struct EngineSpecStore {
  n: int,
  cap: int,
  e_name: i64_buf,
  e_desc: i64_buf,
  e_bin: i64_buf,
  e_cmd: i64_buf,
  e_parser: i64_buf,
  e_detect: i64_buf,
  e_filter_flag: i64_buf,
  e_tag_flag: i64_buf,
  e_cwd: i64_buf,
  e_junit_file: i64_buf,
  e_env: i64_buf,
  e_retries: i64_buf,
  e_source: i64_buf,
}

struct ProfileStore {
  n: int,
  cap: int,
  p_name: i64_buf,
  p_engines: i64_buf,
  p_filter: i64_buf,
  p_tag: i64_buf,
  p_retries: i64_buf,
  p_fail_fast: i64_buf,
  p_junit: i64_buf,
  p_json: i64_buf,
  p_html: i64_buf,
  p_reporters: i64_buf,
  p_title: i64_buf,
}

struct DefectRuleStore {
  n: int,
  cap: int,
  d_name: i64_buf,
  d_category: i64_buf,
  d_rule: i64_buf,
  d_contains: i64_buf,
  d_source: i64_buf,
}

struct ReporterStore {
  n: int,
  cap: int,
  r_name: i64_buf,
  r_desc: i64_buf,
  r_cmd: i64_buf,
  r_enabled: i64_buf,
  r_source: i64_buf,
}

struct HookConfig {
  before_run: str,
  after_run: str,
  before_engine: str,
  after_engine: str,
}

struct ServiceStore {
  n: int,
  cap: int,
  sv_name: i64_buf,
  sv_kind: i64_buf,
  sv_cmd: i64_buf,
  sv_cwd: i64_buf,
  sv_port: i64_buf,
  sv_url: i64_buf,
  sv_health: i64_buf,
  sv_env: i64_buf,
  sv_depends: i64_buf,
  sv_autostart: i64_buf,
}

struct ContainerStore {
  n: int,
  cap: int,
  c_name: i64_buf,
  c_image: i64_buf,
  c_port: i64_buf,
  c_env: i64_buf,
  c_cmd: i64_buf,
  c_wait_ms: i64_buf,
}

struct CodegenStore {
  n: int,
  cap: int,
  cg_name: i64_buf,
  cg_cmd: i64_buf,
  cg_out: i64_buf,
  cg_cwd: i64_buf,
}

struct ExtConfig {
  pool: Bytes,
  loaded_files: Bytes,
  n_loaded: int,
  default_engine: str,
  default_title: str,
  default_retries: int,
  default_fail_fast: int,
  env_pairs: Bytes,
  engines: EngineSpecStore,
  profiles: ProfileStore,
  defects: DefectRuleStore,
  reporters: ReporterStore,
  services: ServiceStore,
  containers: ContainerStore,
  codegens: CodegenStore,
  hooks: HookConfig,
}

fn cfg_intern(mut cfg: ExtConfig, s: str) -> int {
  let n = len(s)
  if n == 0 { return 0 }
  let off = cfg.pool.n
  add(cfg.pool, s)
  return (off << 32) + n
}

fn cfg_str(cfg: ExtConfig, span: int) -> str {
  if span == 0 { return "" }
  let off = span >> 32
  let n = span & 4294967295
  if n <= 0 || off < 0 || off + n > cfg.pool.n { return "" }
  return io_string(cfg.pool.data, off, n)
}

fn find_engine_cfg(cfg: ExtConfig, name: str) -> int {
  for i in irange(0, cfg.engines.n) {
    if str_eq(cfg_str(cfg, cfg.engines.e_name[i]), name) { return i }
  }
  return -1
}

fn upsert_engine_cfg(mut cfg: ExtConfig, name: str, source: str) -> int {
  let ex = find_engine_cfg(cfg, name)
  if ex >= 0 {
    if len(source) > 0 && !str_eq(source, "builtin") {
      cfg.engines.e_source[ex] = cfg_intern(cfg, source)
    }
    return ex
  }
  if cfg.engines.n >= cfg.engines.cap { return -1 }
  let i = cfg.engines.n
  cfg.engines.e_name[i] = cfg_intern(cfg, name)
  cfg.engines.e_desc[i] = 0
  cfg.engines.e_bin[i] = 0
  cfg.engines.e_cmd[i] = 0
  cfg.engines.e_parser[i] = 0
  cfg.engines.e_detect[i] = 0
  cfg.engines.e_filter_flag[i] = 0
  cfg.engines.e_tag_flag[i] = 0
  cfg.engines.e_cwd[i] = 0
  cfg.engines.e_junit_file[i] = 0
  cfg.engines.e_env[i] = 0
  cfg.engines.e_retries[i] = -1
  cfg.engines.e_source[i] = cfg_intern(cfg, source)
  cfg.engines.n += 1
  return i
}

fn _reg_builtin(mut cfg: ExtConfig, name: str, bin: str, parser: str, desc: str) {
  let idx = upsert_engine_cfg(cfg, name, "builtin")
  if idx >= 0 {
    cfg.engines.e_bin[idx] = cfg_intern(cfg, bin)
    cfg.engines.e_parser[idx] = cfg_intern(cfg, parser)
    cfg.engines.e_desc[idx] = cfg_intern(cfg, desc)
  }
}

fn register_builtin_engines(mut cfg: ExtConfig) {
  _reg_builtin(cfg, "rush", "rush-asm", "airbug", "Native Rush ARM64 JIT/AOT test_*.r & @@AIRBUG suite runner")
  _reg_builtin(cfg, "cargo", "cargo", "cargo", "Rust cargo test (libtest output parser)")
  _reg_builtin(cfg, "nextest", "cargo", "nextest", "Rust cargo nextest run")
  _reg_builtin(cfg, "pytest", "pytest", "pytest", "Python pytest (-v -rA)")
  _reg_builtin(cfg, "vitest", "npx", "vitest", "JS/TS Vitest (--reporter=verbose)")
  _reg_builtin(cfg, "jest", "npx", "jest", "JS/TS Jest (--verbose)")
  _reg_builtin(cfg, "go", "go", "go", "Go test (-v ./...)")
  _reg_builtin(cfg, "dotnet", "dotnet", "dotnet", ".NET test (console normal)")
  _reg_builtin(cfg, "tap", "sh", "tap", "Any TAP v13/v14 producer (--cmd)")
  _reg_builtin(cfg, "custom", "sh", "auto", "Any custom command or script (--cmd)")
}

fn new_ext_config() -> ExtConfig {
  let ecap = 64
  let pcap = 32
  let dcap = 64
  let rcap = 32
  mut cfg = ExtConfig {
    pool: bytes(16384),
    loaded_files: bytes(1024),
    n_loaded: 0,
    default_engine: "",
    default_title: "",
    default_retries: -1,
    default_fail_fast: -1,
    env_pairs: bytes(512),
    engines: EngineSpecStore {
      n: 0,
      cap: ecap,
      e_name: i64_buf(ecap),
      e_desc: i64_buf(ecap),
      e_bin: i64_buf(ecap),
      e_cmd: i64_buf(ecap),
      e_parser: i64_buf(ecap),
      e_detect: i64_buf(ecap),
      e_filter_flag: i64_buf(ecap),
      e_tag_flag: i64_buf(ecap),
      e_cwd: i64_buf(ecap),
      e_junit_file: i64_buf(ecap),
      e_env: i64_buf(ecap),
      e_retries: i64_buf(ecap),
      e_source: i64_buf(ecap),
    },
    profiles: ProfileStore {
      n: 0,
      cap: pcap,
      p_name: i64_buf(pcap),
      p_engines: i64_buf(pcap),
      p_filter: i64_buf(pcap),
      p_tag: i64_buf(pcap),
      p_retries: i64_buf(pcap),
      p_fail_fast: i64_buf(pcap),
      p_junit: i64_buf(pcap),
      p_json: i64_buf(pcap),
      p_html: i64_buf(pcap),
      p_reporters: i64_buf(pcap),
      p_title: i64_buf(pcap),
    },
    defects: DefectRuleStore {
      n: 0,
      cap: dcap,
      d_name: i64_buf(dcap),
      d_category: i64_buf(dcap),
      d_rule: i64_buf(dcap),
      d_contains: i64_buf(dcap),
      d_source: i64_buf(dcap),
    },
    reporters: ReporterStore {
      n: 0,
      cap: rcap,
      r_name: i64_buf(rcap),
      r_desc: i64_buf(rcap),
      r_cmd: i64_buf(rcap),
      r_enabled: i64_buf(rcap),
      r_source: i64_buf(rcap),
    },
    services: ServiceStore {
      n: 0,
      cap: rcap,
      sv_name: i64_buf(rcap),
      sv_kind: i64_buf(rcap),
      sv_cmd: i64_buf(rcap),
      sv_cwd: i64_buf(rcap),
      sv_port: i64_buf(rcap),
      sv_url: i64_buf(rcap),
      sv_health: i64_buf(rcap),
      sv_env: i64_buf(rcap),
      sv_depends: i64_buf(rcap),
      sv_autostart: i64_buf(rcap),
    },
    containers: ContainerStore {
      n: 0,
      cap: rcap,
      c_name: i64_buf(rcap),
      c_image: i64_buf(rcap),
      c_port: i64_buf(rcap),
      c_env: i64_buf(rcap),
      c_cmd: i64_buf(rcap),
      c_wait_ms: i64_buf(rcap),
    },
    codegens: CodegenStore {
      n: 0,
      cap: rcap,
      cg_name: i64_buf(rcap),
      cg_cmd: i64_buf(rcap),
      cg_out: i64_buf(rcap),
      cg_cwd: i64_buf(rcap),
    },
    hooks: HookConfig {
      before_run: "",
      after_run: "",
      before_engine: "",
      after_engine: "",
    },
  }
  register_builtin_engines(cfg)
  return cfg
}

fn find_profile_cfg(cfg: ExtConfig, name: str) -> int {
  for i in irange(0, cfg.profiles.n) {
    if str_eq(cfg_str(cfg, cfg.profiles.p_name[i]), name) { return i }
  }
  return -1
}

fn upsert_profile_cfg(mut cfg: ExtConfig, name: str) -> int {
  let ex = find_profile_cfg(cfg, name)
  if ex >= 0 { return ex }
  if cfg.profiles.n >= cfg.profiles.cap { return -1 }
  let i = cfg.profiles.n
  cfg.profiles.p_name[i] = cfg_intern(cfg, name)
  cfg.profiles.p_engines[i] = 0
  cfg.profiles.p_filter[i] = 0
  cfg.profiles.p_tag[i] = 0
  cfg.profiles.p_retries[i] = -1
  cfg.profiles.p_fail_fast[i] = -1
  cfg.profiles.p_junit[i] = 0
  cfg.profiles.p_json[i] = 0
  cfg.profiles.p_html[i] = 0
  cfg.profiles.p_reporters[i] = 0
  cfg.profiles.p_title[i] = 0
  cfg.profiles.n += 1
  return i
}

fn find_defect_cfg(cfg: ExtConfig, name: str) -> int {
  for i in irange(0, cfg.defects.n) {
    if str_eq(cfg_str(cfg, cfg.defects.d_name[i]), name) { return i }
  }
  return -1
}

fn upsert_defect_cfg(mut cfg: ExtConfig, name: str, source: str) -> int {
  let ex = find_defect_cfg(cfg, name)
  if ex >= 0 {
    cfg.defects.d_source[ex] = cfg_intern(cfg, source)
    return ex
  }
  if cfg.defects.n >= cfg.defects.cap { return -1 }
  let i = cfg.defects.n
  cfg.defects.d_name[i] = cfg_intern(cfg, name)
  cfg.defects.d_category[i] = cfg_intern(cfg, "product_bug")
  cfg.defects.d_rule[i] = cfg_intern(cfg, name)
  cfg.defects.d_contains[i] = 0
  cfg.defects.d_source[i] = cfg_intern(cfg, source)
  cfg.defects.n += 1
  return i
}

fn find_reporter_cfg(cfg: ExtConfig, name: str) -> int {
  for i in irange(0, cfg.reporters.n) {
    if str_eq(cfg_str(cfg, cfg.reporters.r_name[i]), name) { return i }
  }
  return -1
}

fn upsert_reporter_cfg(mut cfg: ExtConfig, name: str, source: str) -> int {
  let ex = find_reporter_cfg(cfg, name)
  if ex >= 0 {
    cfg.reporters.r_source[ex] = cfg_intern(cfg, source)
    return ex
  }
  if cfg.reporters.n >= cfg.reporters.cap { return -1 }
  let i = cfg.reporters.n
  cfg.reporters.r_name[i] = cfg_intern(cfg, name)
  cfg.reporters.r_desc[i] = 0
  cfg.reporters.r_cmd[i] = 0
  cfg.reporters.r_enabled[i] = 0
  cfg.reporters.r_source[i] = cfg_intern(cfg, source)
  cfg.reporters.n += 1
  return i
}

fn find_service_cfg(cfg: ExtConfig, name: str) -> int {
  for i in irange(0, cfg.services.n) {
    if str_eq(cfg_str(cfg, cfg.services.sv_name[i]), name) { return i }
  }
  return -1
}

fn upsert_service_cfg(mut cfg: ExtConfig, name: str) -> int {
  let ex = find_service_cfg(cfg, name)
  if ex >= 0 { return ex }
  if cfg.services.n >= cfg.services.cap { return -1 }
  let i = cfg.services.n
  cfg.services.sv_name[i] = cfg_intern(cfg, name)
  cfg.services.sv_kind[i] = 0
  cfg.services.sv_cmd[i] = 0
  cfg.services.sv_cwd[i] = 0
  cfg.services.sv_port[i] = 0
  cfg.services.sv_url[i] = 0
  cfg.services.sv_health[i] = 0
  cfg.services.sv_env[i] = 0
  cfg.services.sv_depends[i] = 0
  cfg.services.sv_autostart[i] = 1
  cfg.services.n += 1
  return i
}

fn find_container_cfg(cfg: ExtConfig, name: str) -> int {
  for i in irange(0, cfg.containers.n) {
    if str_eq(cfg_str(cfg, cfg.containers.c_name[i]), name) { return i }
  }
  return -1
}

fn upsert_container_cfg(mut cfg: ExtConfig, name: str) -> int {
  let ex = find_container_cfg(cfg, name)
  if ex >= 0 { return ex }
  if cfg.containers.n >= cfg.containers.cap { return -1 }
  let i = cfg.containers.n
  cfg.containers.c_name[i] = cfg_intern(cfg, name)
  cfg.containers.c_image[i] = 0
  cfg.containers.c_port[i] = 0
  cfg.containers.c_env[i] = 0
  cfg.containers.c_cmd[i] = 0
  cfg.containers.c_wait_ms[i] = 15000
  cfg.containers.n += 1
  return i
}

fn find_codegen_cfg(cfg: ExtConfig, name: str) -> int {
  for i in irange(0, cfg.codegens.n) {
    if str_eq(cfg_str(cfg, cfg.codegens.cg_name[i]), name) { return i }
  }
  return -1
}

fn upsert_codegen_cfg(mut cfg: ExtConfig, name: str) -> int {
  let ex = find_codegen_cfg(cfg, name)
  if ex >= 0 { return ex }
  if cfg.codegens.n >= cfg.codegens.cap { return -1 }
  let i = cfg.codegens.n
  cfg.codegens.cg_name[i] = cfg_intern(cfg, name)
  cfg.codegens.cg_cmd[i] = 0
  cfg.codegens.cg_out[i] = 0
  cfg.codegens.cg_cwd[i] = 0
  cfg.codegens.n += 1
  return i
}

fn _strip_toml_comment(raw: str) -> str {
  let b = data(raw)
  mut in_dq = 0
  mut in_sq = 0
  mut end_i = b.n
  for i in irange(0, b.n) {
    let c = b.data[i]
    if c == 34 && !in_sq {
      in_dq = !in_dq
    } else {
      if c == 39 && !in_dq {
        in_sq = !in_sq
      } else {
        if c == 35 && !in_dq && !in_sq {
          end_i = i
          break
        }
      }
    }
  }
  return str_unquote(str_slice(raw, 0, end_i))
}

fn _apply_kv(mut cfg: ExtConfig, sec_kind: str, sec_id: str, k: str, v: str, src: str) {
  if str_eq(sec_kind, "airbug") {
    if str_eq(k, "title") { cfg.default_title = v }
    if str_eq(k, "default_engine") || str_eq(k, "engine") { cfg.default_engine = v }
    if str_eq(k, "retries") { cfg.default_retries = parse_int(v, cfg.default_retries) }
    if str_eq(k, "fail_fast") { cfg.default_fail_fast = parse_bool(v, cfg.default_fail_fast) }
    return 1
  }
  if str_eq(sec_kind, "env") {
    argv_push(cfg.env_pairs, str_join3(k, "=", v))
    return 1
  }
  if str_eq(sec_kind, "hooks") {
    if str_eq(k, "before_run") { cfg.hooks.before_run = v }
    if str_eq(k, "after_run") { cfg.hooks.after_run = v }
    if str_eq(k, "before_engine") { cfg.hooks.before_engine = v }
    if str_eq(k, "after_engine") { cfg.hooks.after_engine = v }
    return 1
  }
  if str_eq(sec_kind, "engine") && len(sec_id) > 0 {
    let idx = upsert_engine_cfg(cfg, sec_id, src)
    if idx < 0 { return 0 }
    if str_eq(k, "desc") { cfg.engines.e_desc[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "bin") { cfg.engines.e_bin[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "cmd") {
      cfg.engines.e_cmd[idx] = cfg_intern(cfg, v)
      if len(cfg_str(cfg, cfg.engines.e_bin[idx])) == 0 {
        cfg.engines.e_bin[idx] = cfg_intern(cfg, "sh")
      }
    }
    if str_eq(k, "parser") { cfg.engines.e_parser[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "detect_file") || str_eq(k, "detect") { cfg.engines.e_detect[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "filter_flag") { cfg.engines.e_filter_flag[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "tag_flag") { cfg.engines.e_tag_flag[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "cwd") { cfg.engines.e_cwd[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "junit_file") { cfg.engines.e_junit_file[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "env") { cfg.engines.e_env[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "retries") { cfg.engines.e_retries[idx] = parse_int(v, -1) }
    return 1
  }
  if str_eq(sec_kind, "profile") && len(sec_id) > 0 {
    let idx = upsert_profile_cfg(cfg, sec_id)
    if idx < 0 { return 0 }
    if str_eq(k, "engines") || str_eq(k, "engine") { cfg.profiles.p_engines[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "filter") { cfg.profiles.p_filter[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "tag") { cfg.profiles.p_tag[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "retries") { cfg.profiles.p_retries[idx] = parse_int(v, -1) }
    if str_eq(k, "fail_fast") { cfg.profiles.p_fail_fast[idx] = parse_bool(v, -1) }
    if str_eq(k, "junit") { cfg.profiles.p_junit[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "json") { cfg.profiles.p_json[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "html") { cfg.profiles.p_html[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "reporters") || str_eq(k, "reporter") { cfg.profiles.p_reporters[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "title") { cfg.profiles.p_title[idx] = cfg_intern(cfg, v) }
    return 1
  }
  if str_eq(sec_kind, "defect") && len(sec_id) > 0 {
    let idx = upsert_defect_cfg(cfg, sec_id, src)
    if idx < 0 { return 0 }
    if str_eq(k, "category") { cfg.defects.d_category[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "rule") { cfg.defects.d_rule[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "contains") { cfg.defects.d_contains[idx] = cfg_intern(cfg, v) }
    return 1
  }
  if str_eq(sec_kind, "reporter") && len(sec_id) > 0 {
    let idx = upsert_reporter_cfg(cfg, sec_id, src)
    if idx < 0 { return 0 }
    if str_eq(k, "desc") { cfg.reporters.r_desc[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "cmd") { cfg.reporters.r_cmd[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "enabled") { cfg.reporters.r_enabled[idx] = parse_bool(v, 1) }
    return 1
  }
  if (str_eq(sec_kind, "service") || str_eq(sec_kind, "app") || str_eq(sec_kind, "desktop") || str_eq(sec_kind, "cli") || str_eq(sec_kind, "tool") || str_eq(sec_kind, "task")) && len(sec_id) > 0 {
    let idx = upsert_service_cfg(cfg, sec_id)
    if idx < 0 { return 0 }
    if cfg.services.sv_kind[idx] == 0 {
      if str_eq(sec_kind, "app") || str_eq(sec_kind, "desktop") {
        cfg.services.sv_kind[idx] = cfg_intern(cfg, "desktop")
      } else {
        if str_eq(sec_kind, "cli") || str_eq(sec_kind, "tool") || str_eq(sec_kind, "task") {
          cfg.services.sv_kind[idx] = cfg_intern(cfg, "cli")
        } else {
          cfg.services.sv_kind[idx] = cfg_intern(cfg, "service")
        }
      }
    }
    if str_eq(k, "kind") { cfg.services.sv_kind[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "cmd") { cfg.services.sv_cmd[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "cwd") { cfg.services.sv_cwd[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "port") { cfg.services.sv_port[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "url") || str_eq(k, "addr") { cfg.services.sv_url[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "health") { cfg.services.sv_health[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "env") { cfg.services.sv_env[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "depends_on") { cfg.services.sv_depends[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "autostart") { cfg.services.sv_autostart[idx] = parse_bool(v, 1) }
    if str_eq(k, "manual") && parse_bool(v, 0) == 1 { cfg.services.sv_autostart[idx] = 0 }
    return 1
  }
  if str_eq(sec_kind, "container") && len(sec_id) > 0 {
    let idx = upsert_container_cfg(cfg, sec_id)
    if idx < 0 { return 0 }
    if str_eq(k, "image") { cfg.containers.c_image[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "port") { cfg.containers.c_port[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "env") { cfg.containers.c_env[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "cmd") { cfg.containers.c_cmd[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "wait_ms") { cfg.containers.c_wait_ms[idx] = parse_int(v, 15000) }
    return 1
  }
  if (str_eq(sec_kind, "codegen") || str_eq(sec_kind, "testgen")) && len(sec_id) > 0 {
    let idx = upsert_codegen_cfg(cfg, sec_id)
    if idx < 0 { return 0 }
    if str_eq(k, "cmd") { cfg.codegens.cg_cmd[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "out") { cfg.codegens.cg_out[idx] = cfg_intern(cfg, v) }
    if str_eq(k, "cwd") { cfg.codegens.cg_cwd[idx] = cfg_intern(cfg, v) }
    return 1
  }
  return 0
}

fn load_config_file(mut cfg: ExtConfig, path: str) -> int {
  if !is_file_or_link(path) { return 0 }
  let fb = read_file_bytes(path)
  if fb.bad { return 0 }
  argv_push(cfg.loaded_files, path)
  cfg.n_loaded += 1

  mut sec_kind = "airbug"
  mut sec_id = ""
  mut start = 0
  for i in irange(0, fb.n + 1) {
    if i == fb.n || fb.data[i] == 10 {
      if i > start {
        let ln = str_trim(io_string(fb.data, start, i - start))
        if len(ln) > 0 {
          let b = data(ln)
          let c0 = b.data[0]
          if c0 != 35 && c0 != 59 {
            if c0 == 91 {
              let rb = str_find(ln, "]", 1)
              if rb > 1 {
                let sec = str_trim(str_slice(ln, 1, rb))
                let dot = str_find(sec, ".", 0)
                if dot > 0 {
                  sec_kind = str_trim(str_slice(sec, 0, dot))
                  sec_id = str_unquote(str_trim(str_slice(sec, dot + 1, len(sec))))
                } else {
                  sec_kind = sec
                  sec_id = ""
                }
              }
            } else {
              let eq = str_find(ln, "=", 0)
              if eq > 0 {
                let k = str_trim(str_slice(ln, 0, eq))
                let v = _strip_toml_comment(str_trim(str_slice(ln, eq + 1, len(ln))))
                _apply_kv(cfg, sec_kind, sec_id, k, v, path)
              }
            }
          }
        }
      }
      start = i + 1
    }
  }
  return 1
}

fn load_plugin_dir(mut cfg: ExtConfig, dir_path: str) {
  if !is_dir(dir_path) { return 0 }
  mut buf = u8_buf(131072)
  let sz = io_listdir(dir_path, buf)
  if sz <= 0 { return 0 }
  mut i = 0
  while i < sz {
    i += 1
    let start = i
    while i < sz && buf[i] != 0 { i += 1 }
    let fname = io_string(buf, start, i - start)
    if str_ends(fname, ".toml") || str_ends(fname, ".ini") {
      load_config_file(cfg, path_join(dir_path, fname))
    }
    i += 1
  }
  return 1
}

fn load_all_configs(mut cfg: ExtConfig, abs_dir: str, opts: CliOpts) {
  let home = io_env("HOME")
  if len(home) > 0 {
    load_plugin_dir(cfg, path_join(home, ".airbug/plugins"))
  }
  load_plugin_dir(cfg, path_join(abs_dir, ".airbug/plugins"))

  if len(opts.config_path) > 0 {
    load_config_file(cfg, opts.config_path)
  } else {
    let p1 = path_join(abs_dir, "airbug.toml")
    if is_file_or_link(p1) {
      load_config_file(cfg, p1)
    } else {
      let p2 = path_join(abs_dir, ".airbug.toml")
      if is_file_or_link(p2) {
        load_config_file(cfg, p2)
      }
    }
  }

  if len(opts.plugins_csv) > 0 {
    let pb = data(opts.plugins_csv)
    mut start = 0
    for i in irange(0, pb.n + 1) {
      if i == pb.n || pb.data[i] == 44 {
        if i > start {
          let p = str_trim(io_string(pb.data, start, i - start))
          if is_dir(p) {
            load_plugin_dir(cfg, p)
          } else {
            load_config_file(cfg, p)
          }
        }
        start = i + 1
      }
    }
  }
}

fn apply_config_to_opts(mut opts: CliOpts, cfg: ExtConfig) -> int {
  mut p_set_retries = 0
  mut p_set_ff = 0

  if len(opts.profile) > 0 {
    let pi = find_profile_cfg(cfg, opts.profile)
    if pi < 0 {
      err_line(str_cat("airbug-rush: unknown profile: ", opts.profile))
      return 0
    }
    let peng = cfg_str(cfg, cfg.profiles.p_engines[pi])
    if len(peng) > 0 && len(opts.engines_csv) == 0 && str_eq(opts.engine, "auto") {
      opts.engines_csv = peng
    }
    let pflt = cfg_str(cfg, cfg.profiles.p_filter[pi])
    if len(pflt) > 0 && len(opts.filter) == 0 { opts.filter = pflt }
    let ptag = cfg_str(cfg, cfg.profiles.p_tag[pi])
    if len(ptag) > 0 && len(opts.tag) == 0 { opts.tag = ptag }
    let pret = cfg.profiles.p_retries[pi]
    if pret >= 0 {
      p_set_retries = 1
      if opts.retries == 0 { opts.retries = pret }
    }
    let pff = cfg.profiles.p_fail_fast[pi]
    if pff >= 0 {
      p_set_ff = 1
      if opts.fail_fast == 0 { opts.fail_fast = pff }
    }
    let pju = cfg_str(cfg, cfg.profiles.p_junit[pi])
    if len(pju) > 0 && len(opts.junit_path) == 0 { opts.junit_path = pju }
    let pjs = cfg_str(cfg, cfg.profiles.p_json[pi])
    if len(pjs) > 0 && len(opts.json_path) == 0 { opts.json_path = pjs }
    let pht = cfg_str(cfg, cfg.profiles.p_html[pi])
    if len(pht) > 0 && len(opts.html_path) == 0 { opts.html_path = pht }
    let pti = cfg_str(cfg, cfg.profiles.p_title[pi])
    if len(pti) > 0 && str_eq(opts.title, "airbug-rush") { opts.title = pti }
    let prep = cfg_str(cfg, cfg.profiles.p_reporters[pi])
    if len(prep) > 0 {
      let rb = data(prep)
      mut st = 0
      for i in irange(0, rb.n + 1) {
        if i == rb.n || rb.data[i] == 44 {
          if i > st {
            let tok = str_trim(io_string(rb.data, st, i - st))
            if !csv_has(opts.reporters_csv, tok) {
              opts.reporters_csv = csv_append(opts.reporters_csv, tok)
            }
          }
          st = i + 1
        }
      }
    }
  }

  if str_eq(opts.title, "airbug-rush") && len(cfg.default_title) > 0 {
    opts.title = cfg.default_title
  }
  if !p_set_retries && opts.retries == 0 && cfg.default_retries > 0 {
    opts.retries = cfg.default_retries
  }
  if !p_set_ff && opts.fail_fast == 0 && cfg.default_fail_fast > 0 {
    opts.fail_fast = cfg.default_fail_fast
  }
  return 1
}

fn nul_join_spaces(b: Bytes) -> str {
  if b.n <= 0 { return "" }
  mut out = bytes(b.n + 16)
  mut start = 0
  mut first = 1
  for i in irange(0, b.n) {
    if b.data[i] == 0 {
      if i > start {
        if !first { byte(out, 32) }
        add(out, sh_quote(io_string(b.data, start, i - start)))
        first = 0
      }
      start = i + 1
    }
  }
  return bstr(out)
}

fn expand_template(tmpl: str, r: RunData, opts: CliOpts, engine: str, run_dir: str) -> str {
  if !str_has(tmpl, "{") { return tmpl }
  mut s = str_replace_all(tmpl, "{root}", r.root)
  s = str_replace_all(s, "{engine}", engine)
  s = str_replace_all(s, "{filter}", opts.filter)
  s = str_replace_all(s, "{tag}", opts.tag)
  s = str_replace_all(s, "{run_dir}", run_dir)
  s = str_replace_all(s, "{cmd}", opts.custom_cmd)
  s = str_replace_all(s, "{extra}", nul_join_spaces(opts.extra))
  s = str_replace_all(s, "{title}", r.title)
  s = str_replace_all(s, "{report_json}", path_join(run_dir, "report.json"))
  s = str_replace_all(s, "{manifest_json}", path_join(run_dir, "manifest.json"))
  s = str_replace_all(s, "{progress_json}", path_join(run_dir, "progress.json"))
  s = str_replace_all(s, "{html_report}", path_join(run_dir, "index.html"))
  s = str_replace_all(s, "{junit_xml}", opts.junit_path)
  s = str_replace_all(s, "{total}", int_str(r.n_tests))
  s = str_replace_all(s, "{passed}", int_str(r.passed))
  s = str_replace_all(s, "{failed}", int_str(r.failed))
  s = str_replace_all(s, "{skipped}", int_str(r.skipped))
  s = str_replace_all(s, "{flaky}", int_str(r.flaky))
  return s
}

fn write_starter_config(root_dir: str) -> int {
  let cfg_path = path_join(root_dir, "airbug.toml")
  if is_file_or_link(cfg_path) {
    err_line(str_cat("airbug-rush: already exists: ", cfg_path))
    return 1
  }
  mut b = bytes(2048)
  add(b, "# airbug-rush declarative configuration & extensibility manifest"); add_nl(b)
  add(b, "[airbug]"); add_nl(b)
  add(b, "title = "); byte(b, 34); add(b, "airbug-rush"); byte(b, 34); add_nl(b)
  add(b, "default_engine = "); byte(b, 34); add(b, "auto"); byte(b, 34); add_nl(b)
  add(b, "retries = 0"); add_nl(b)
  add(b, "fail_fast = false"); add_nl(b)
  add_nl(b)
  add(b, "[profile.ci]"); add_nl(b)
  add(b, "retries = 1"); add_nl(b)
  add(b, "fail_fast = false"); add_nl(b)
  add_nl(b)
  add(b, "# [env]"); add_nl(b)
  add(b, "# RUST_BACKTRACE = "); byte(b, 34); add(b, "1"); byte(b, 34); add_nl(b)
  add_nl(b)
  add(b, "# [hooks]"); add_nl(b)
  add(b, "# before_run = "); byte(b, 34); add(b, "echo starting {title}"); byte(b, 34); add_nl(b)
  add(b, "# after_run = "); byte(b, 34); add(b, "echo finished {passed}/{total}"); byte(b, 34); add_nl(b)
  add(b, "# before_engine = "); byte(b, 34); add(b, "echo running {engine}"); byte(b, 34); add_nl(b)
  add(b, "# after_engine = "); byte(b, 34); add(b, "echo done {engine}"); byte(b, 34); add_nl(b)
  add_nl(b)
  add(b, "# [engine.bun]"); add_nl(b)
  add(b, "# desc = "); byte(b, 34); add(b, "Bun test runner"); byte(b, 34); add_nl(b)
  add(b, "# bin = "); byte(b, 34); add(b, "bun"); byte(b, 34); add_nl(b)
  add(b, "# detect_file = "); byte(b, 34); add(b, "bun.lockb"); byte(b, 34); add_nl(b)
  add(b, "# cmd = "); byte(b, 34); add(b, "bun test"); byte(b, 34); add_nl(b)
  add(b, "# filter_flag = "); byte(b, 34); add(b, "-t"); byte(b, 34); add_nl(b)
  add(b, "# parser = "); byte(b, 34); add(b, "vitest"); byte(b, 34); add(b, "  # or tap / junit / cmd:./my_parser.py"); add_nl(b)
  add_nl(b)
  add(b, "# [defect.rate_limit]"); add_nl(b)
  add(b, "# category = "); byte(b, 34); add(b, "infrastructure"); byte(b, 34); add_nl(b)
  add(b, "# rule = "); byte(b, 34); add(b, "rate_limit"); byte(b, 34); add_nl(b)
  add(b, "# contains = "); byte(b, 34); add(b, "429 Too Many Requests"); byte(b, 34); add_nl(b)
  add_nl(b)
  add(b, "# [reporter.summary]"); add_nl(b)
  add(b, "# desc = "); byte(b, 34); add(b, "Write markdown summary"); byte(b, 34); add_nl(b)
  add(b, "# enabled = true"); add_nl(b)
  add(b, "# cmd = "); byte(b, 34); add(b, "echo 'Tests: {passed}/{total}' > {run_dir}/summary.md"); byte(b, 34); add_nl(b)
  if write_file_bytes(cfg_path, b) {
    out_line(str_cat("Created ", cfg_path))
    return 0
  }
  err_line(str_cat("airbug-rush: failed to write ", cfg_path))
  return 1
}
