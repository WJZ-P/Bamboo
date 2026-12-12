//! 管理协议逐字段对拍。 / Field-by-field management protocol comparison.

use serde_json::{Value, json};
use std::fs;

const SOURCE: &str = "tools/mc-bamboo-vanilla/java/ManagementOracle.java";

pub fn run(java: &str, broken: bool) -> Result<(), String> {
    let path = crate::workspace_root()
        .join("target/agent-tmp")
        .join(format!("management-{}", std::process::id()));
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    let result = path.join("official.json");
    let output = crate::official_program(java, SOURCE)?
        .arg(&result)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let expected: Value = serde_json::from_slice(&fs::read(result).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut actual =
        json!({"id":1,"jsonrpc":"2.0","result":mc_bamboo_server::management_discovery()});
    if broken {
        actual["result"]["methods"][0]["name"] = json!("changed");
    }
    if expected != actual {
        return Err("rpc.discover mismatch".into());
    }
    println!(
        "management-oracle: rpc.discover matched, {} entries",
        actual["result"]["methods"].as_array().unwrap().len()
    );
    Ok(())
}
