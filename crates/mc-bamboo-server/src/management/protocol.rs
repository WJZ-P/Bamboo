//! 同一份发现数据定义可调用的方法和按名参数。
//! Discovery metadata also defines the callable methods and their named parameters.

use serde_json::{Value, json};
use std::sync::LazyLock;

static DESCRIPTION: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(mc_bamboo_data::JSON_RPC_SCHEMA).expect("内置的管理接口描述")
});

fn error(id: &Value, code: i32, data: impl AsRef<str>) -> Value {
    let message = match code {
        -32700 => "Parse error",
        -32600 => "Invalid Request",
        -32601 => "Method not found",
        -32602 => "Invalid params",
        _ => "Internal error",
    };
    let mut result = json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}});
    if !data.as_ref().trim().is_empty() {
        result["error"]["data"] = json!(data.as_ref());
    }
    result
}

fn argument(key: Option<&str>, params: Option<&Value>) -> Result<Value, String> {
    match (key, params) {
        (None, None) => Ok(Value::Null),
        (None, Some(Value::Array(a))) if a.is_empty() => Ok(Value::Null),
        (None, _) => Err("Expected no params, or an empty array".into()),
        (Some(name), Some(Value::Object(map))) => map.get(name).cloned().ok_or_else(|| {
            format!("Params passed by-name, but expected param [{name}] does not exist")
        }),
        (Some(_), Some(Value::Array(a))) if a.len() == 1 => Ok(a[0].clone()),
        (Some(_), Some(Value::Array(_))) => {
            Err("Expected exactly one element in the params array".into())
        }
        _ => Err("Expected params as array or named".into()),
    }
}

async fn dispatch<F: Future<Output = Result<Value, String>>>(
    ready: bool,
    item: &Value,
    id: &Value,
    name: &str,
    call: &mut impl FnMut(&'static str, Value) -> F,
) -> Result<Value, Value> {
    let (namespace, path) = name.split_once(':').unwrap_or(("", name));
    let valid =
        |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-');
    if !namespace.bytes().all(valid) || !path.bytes().all(|b| b == b'/' || valid(b)) {
        return Err(error(
            id,
            -32600,
            format!("Failed to parse method value: {name}"),
        ));
    }
    let params = item.get("params");
    if matches!(namespace, "" | "minecraft") {
        if path == "rpc.discover" {
            argument(None, params).map_err(|e| error(id, -32602, e))?;
            return Ok(DESCRIPTION.clone());
        }
        let methods = DESCRIPTION["methods"].as_array().expect("管理方法表");
        for m in methods {
            let Some(method) = m["name"]
                .as_str()
                .and_then(|n| n.strip_prefix("minecraft:"))
            else {
                continue;
            };
            if method == path && m.get("result").is_some() {
                if !ready {
                    return Err(error(
                        id,
                        -32600,
                        format!("Method cannot be dispatched pre server initialization: {name}"),
                    ));
                }
                let param = argument(m["params"][0]["name"].as_str(), params)
                    .map_err(|e| error(id, -32602, e))?;
                return call(method, param).await.map_err(|e| error(id, -32602, e));
            }
        }
    }
    Err(error(id, -32601, format!("Method not found: {name}")))
}

async fn single<F: Future<Output = Result<Value, String>>>(
    ready: bool,
    v: &Value,
    call: &mut impl FnMut(&'static str, Value) -> F,
) -> Option<Value> {
    let id = &v["id"];
    let Some(method) = v["method"]
        .as_str()
        .filter(|_| v.get("result").is_none() && v.get("error").is_none())
    else {
        if v.get("method").is_none() && (v.get("result").is_some() ^ v.get("error").is_some()) {
            return None;
        }
        return Some(error(id, -32600, ""));
    };
    if !matches!(id, Value::Null | Value::String(_) | Value::Number(_)) {
        return Some(error(
            &Value::Null,
            -32600,
            "Invalid request id - only String, Number and NULL supported",
        ));
    }
    let response = dispatch(ready, v, id, method, call).await;
    v.get("id")?;
    Some(match response {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(err) => err,
    })
}

pub(super) async fn respond<F: Future<Output = Result<Value, String>>>(
    ready: bool,
    input: &str,
    mut call: impl FnMut(&'static str, Value) -> F,
) -> Option<String> {
    match serde_json::from_str::<Value>(input) {
        Ok(Value::Array(batch)) => {
            let mut result = String::from("[");
            for item in batch {
                if let Some(value) = single(ready, &item, &mut call).await {
                    if result.len() > 1 {
                        result.push(',');
                    }
                    result.push_str(&value.to_string());
                    if result.len() > 8 * 1024 * 1024 {
                        return Some(error(&Value::Null, -32603, "Response too large").to_string());
                    }
                }
            }
            result.push(']');
            Some(result)
        }
        Ok(item) => single(ready, &item, &mut call).await.map(|v| v.to_string()),
        Err(_) => Some(error(&Value::Null, -32700, "").to_string()),
    }
}

#[cfg(feature = "oracle-samples")]
/// 在内存世界里同步运行一次请求。 / Run one request against a synchronous in-memory world.
pub fn management_sample(
    ready: bool,
    input: &Value,
    mut handler: impl FnMut(&str, Value) -> Result<Value, String>,
) -> Option<Value> {
    use std::task::{Context, Poll, Waker};
    let mut call = |method: &'static str, arg| std::future::ready(handler(method, arg));
    let mut task = std::pin::pin!(single(ready, input, &mut call));
    let Poll::Ready(output) = task.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
        unreachable!("同步请求不等待")
    };
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn request(v: Value) -> Option<Value> {
        single(true, &v, &mut |name, param| {
            std::future::ready(Ok(json!([name, param])))
        })
        .await
    }

    #[tokio::test]
    async fn methods_resolve_by_identifier_and_report_the_vanilla_errors() {
        assert_eq!(
            request(json!({"id":1,"method":"minecraft:allowlist/add","params":{"add":[]}}))
                .await
                .unwrap()["result"],
            json!(["allowlist/add", []])
        );
        assert_eq!(
            request(json!({"id":1,"method":"allowlist"})).await.unwrap()["result"],
            json!(["allowlist", null])
        );
        assert_eq!(
            request(json!({"id":1,"method":"rpc.discover"}))
                .await
                .unwrap()["result"],
            *DESCRIPTION
        );
        assert_eq!(
            request(json!({"id":1,"method":"Bad Name"})).await.unwrap()["error"]["data"],
            "Failed to parse method value: Bad Name"
        );
        let missing = request(json!({"id":1,"method":"minecraft:nope"}))
            .await
            .unwrap();
        assert_eq!(missing["error"]["code"], -32601);
        assert_eq!(missing["error"]["data"], "Method not found: minecraft:nope");
    }

    #[tokio::test]
    async fn every_method_of_the_official_schema_is_registered() {
        let schema: Value = serde_json::from_str(mc_bamboo_data::JSON_RPC_SCHEMA).unwrap();
        let mut count = 0;
        for method in schema["methods"].as_array().unwrap() {
            let name = method["name"].as_str().unwrap();
            if name.starts_with("minecraft:notification/") {
                continue;
            }
            let mut input = json!({"id":1,"method":name});
            let value = if let Some(key) = method["params"][0]["name"].as_str() {
                input["params"] = json!({key:42});
                json!(42)
            } else {
                Value::Null
            };
            let response = request(input).await.unwrap();
            assert_eq!(
                response["result"],
                json!([name.strip_prefix("minecraft:").unwrap(), value]),
                "{name}"
            );
            count += 1;
        }
        assert_eq!(count, 68);
    }

    #[test]
    fn params_follow_the_by_position_and_by_name_rules() {
        assert_eq!(
            argument(Some("flush"), Some(&json!([true]))),
            Ok(json!(true))
        );
        assert_eq!(
            argument(Some("flush"), Some(&json!({"flush":false}))),
            Ok(json!(false))
        );
        assert_eq!(
            argument(Some("flush"), Some(&json!({"other":1}))),
            Err("Params passed by-name, but expected param [flush] does not exist".into())
        );
        assert_eq!(
            argument(Some("flush"), Some(&json!([1, 2]))),
            Err("Expected exactly one element in the params array".into())
        );
        assert_eq!(
            argument(Some("flush"), None),
            Err("Expected params as array or named".into())
        );
        assert_eq!(argument(None, Some(&json!([]))), Ok(Value::Null));
        assert_eq!(
            argument(None, Some(&json!({}))),
            Err("Expected no params, or an empty array".into())
        );
    }

    #[test]
    fn errors_encode_in_the_codec_field_order() {
        assert_eq!(
            error(&json!(1), -32600, "  ").to_string(),
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32600,"message":"Invalid Request"}}"#
        );
    }

    #[tokio::test]
    async fn envelopes_split_requests_notifications_and_responses() {
        assert_eq!(
            request(json!({"jsonrpc":"2.0","id":3,"method":"minecraft:players"})).await,
            Some(json!({"jsonrpc":"2.0","id":3,"result":["players",null]}))
        );
        let mut called = false;
        let reply = single(
            true,
            &json!({"method":"minecraft:players"}),
            &mut |method, param| {
                assert_eq!((method, param), ("players", Value::Null));
                called = true;
                std::future::ready(Ok(Value::Null))
            },
        )
        .await;
        assert!(called && reply.is_none());
        assert_eq!(
            request(json!({"id":[1],"method":"minecraft:players"}))
                .await
                .unwrap()["error"]["code"],
            -32600
        );
        assert_eq!(request(json!({"id":1,"result":5})).await, None);
        assert_eq!(
            request(json!({"id":"x"})).await,
            Some(
                json!({"jsonrpc":"2.0","id":"x","error":{"code":-32600,"message":"Invalid Request"}})
            )
        );
    }
}
