use anyhow::{Result, ensure};
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};

/// Validation and invocation use the same ABI and resource limits. No WASI or host imports.
pub enum Call<'a> {
    Command(Option<i64>),
    Panel(Option<&'a [u8]>),
}
pub fn execute(bytes: &[u8], call: Call<'_>) -> Result<String> {
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, bytes)?;
    ensure!(module.imports().next().is_none(), "Imports are disabled");
    let limits = StoreLimitsBuilder::new()
        .memory_size(4 * 1024 * 1024)
        .table_elements(1024)
        .tables(1)
        .memories(1)
        .instances(1)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|limits| limits);
    store.set_fuel(if matches!(call, Call::Panel(_)) {
        5_000_000
    } else {
        500_000
    })?;
    let instance = Linker::new(&engine)
        .instantiate(&mut store, &module)?
        .ensure_no_start(&mut store)?;
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or_else(|| anyhow::anyhow!("Missing memory"))?;
    let (result, max) = match call {
        Call::Command(now) => {
            let run = instance.get_typed_func::<i64, i64>(&store, "nexssh_run")?;
            let Some(now) = now else {
                return Ok(String::new());
            };
            (run.call(&mut store, now)? as u64, 4096)
        }
        Call::Panel(input) => {
            let alloc = instance.get_typed_func::<i32, i32>(&store, "nexssh_buffer")?;
            let view = instance.get_typed_func::<(), i64>(&store, "nexssh_view")?;
            let Some(input) = input else {
                return Ok(String::new());
            };
            ensure!(input.len() <= 65536, "Event too large");
            let address = alloc.call(&mut store, input.len() as i32)? as u32;
            memory.write(&mut store, address as usize, input)?;
            (view.call(&mut store, ())? as u64, 32768)
        }
    };
    let len = (result >> 32) as usize;
    ensure!((1..=max).contains(&len), "Invalid response length");
    let mut output = vec![0; len];
    memory.read(&store, result as u32 as usize, &mut output)?;
    Ok(String::from_utf8(output)?)
}
