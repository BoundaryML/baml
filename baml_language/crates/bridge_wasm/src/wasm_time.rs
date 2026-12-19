use std::sync::Arc;

use js_sys::{Array, BigInt as JsBigInt, Function, Object, Reflect};
use sys_ops::io::{self, CallId, SysOpContext, SysOpOutput, VmBamlError, owned};
use sys_types::{BexHeap, VmInternalError, VmPanic, VmRustFnError};
use wasm_bindgen::{JsCast, JsValue};

pub(crate) struct WasmTime;

const TEMPORAL_LIMIT_NS: i128 = 8_640_000_000_000_000_000_000;

fn temporal() -> Result<Object, VmRustFnError> {
    Reflect::get(&js_sys::global(), &"Temporal".into())
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null())
        .and_then(|v| v.dyn_into::<Object>().ok())
        .ok_or_else(|| {
            VmPanic::HostUnavailable {
                resource: "temporal".to_string(),
                message: "the host JavaScript environment does not provide Temporal".to_string(),
            }
            .into()
        })
}

fn unusable_temporal(context: &str) -> VmRustFnError {
    VmPanic::HostUnavailable {
        resource: "temporal".to_string(),
        message: format!("the host JavaScript environment's Temporal is unusable: {context}"),
    }
    .into()
}

fn other(context: &str, e: &JsValue) -> VmRustFnError {
    unusable_temporal(&format!("{context}: {e:?}"))
}

fn js_bigint(ns: &num_bigint::BigInt) -> Result<JsValue, VmRustFnError> {
    JsBigInt::new(&JsValue::from_str(&ns.to_string()))
        .map(JsValue::from)
        .map_err(|e| {
            VmInternalError::BridgeFailure {
                message: format!("constructing a JS BigInt from {ns}: {e:?}"),
            }
            .into()
        })
}

fn new_zoned_date_time(
    temporal: &Object,
    epoch_ns: &JsValue,
    timezone: &str,
) -> Result<Option<Object>, VmRustFnError> {
    let ctor: Function = Reflect::get(temporal, &"ZonedDateTime".into())
        .map_err(|e| other("accessing Temporal.ZonedDateTime", &e))?
        .dyn_into()
        .map_err(|e| other("Temporal.ZonedDateTime is not a constructor", &e))?;
    let args = Array::of2(epoch_ns, &JsValue::from_str(timezone));
    Ok(Reflect::construct(&ctor, &args)
        .ok()
        .and_then(|v| v.dyn_into::<Object>().ok()))
}

impl io::IoClassTimeInstant for WasmTime {
    fn now(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<owned::time::Instant> {
        let nanos = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .expect("system clock is set before the UNIX epoch")
            .as_nanos();
        SysOpOutput::ok(owned::time::Instant {
            _nanoseconds: Arc::new(num_bigint::BigInt::from(nanos)),
        })
    }
}

impl io::IoNamespaceTime for WasmTime {
    fn system_timezone(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        let result: Result<String, VmRustFnError> = (|| {
            let temporal = temporal()?;
            let now = Reflect::get(&temporal, &"Now".into())
                .map_err(|e| other("accessing Temporal.Now", &e))?;
            let f: Function = Reflect::get(&now, &"timeZoneId".into())
                .map_err(|e| other("accessing Temporal.Now.timeZoneId", &e))?
                .dyn_into()
                .map_err(|e| other("Temporal.Now.timeZoneId is not a function", &e))?;
            f.call0(&now)
                .map_err(|e| other("calling Temporal.Now.timeZoneId", &e))?
                .as_string()
                .ok_or_else(|| unusable_temporal("Temporal.Now.timeZoneId did not return a string"))
        })();
        match result {
            Ok(id) => SysOpOutput::ok(id),
            Err(e) => SysOpOutput::err(e),
        }
    }

    fn _tz_offset_at(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        timezone: String,
        at_ns: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<i64>> {
        let result: Result<Option<i64>, VmRustFnError> = (|| {
            let temporal = temporal()?;
            let clamped = i128::try_from(&*at_ns)
                .unwrap_or(if at_ns.sign() == num_bigint::Sign::Minus {
                    i128::MIN
                } else {
                    i128::MAX
                })
                .clamp(-TEMPORAL_LIMIT_NS, TEMPORAL_LIMIT_NS);
            let epoch_ns = js_bigint(&num_bigint::BigInt::from(clamped))?;
            let Some(zdt) = new_zoned_date_time(&temporal, &epoch_ns, &timezone)? else {
                return Ok(None);
            };
            let offset = Reflect::get(&zdt, &"offsetNanoseconds".into())
                .map_err(|e| other("accessing offsetNanoseconds", &e))?
                .as_f64()
                .ok_or_else(|| unusable_temporal("offsetNanoseconds is not a number"))?;
            #[allow(clippy::cast_possible_truncation)]
            Ok(Some(offset as i64))
        })();
        match result {
            Ok(v) => SysOpOutput::ok(v),
            Err(e) => SysOpOutput::err(e),
        }
    }

    fn _tz_to_instant(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        timezone: String,
        civil_ns: Arc<num_bigint::BigInt>,
        disambiguation: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<Arc<num_bigint::BigInt>>> {
        let result: Result<Option<Arc<num_bigint::BigInt>>, VmRustFnError> = (|| {
            let temporal = temporal()?;
            let in_range = i128::try_from(&*civil_ns)
                .ok()
                .filter(|ns| ns.abs() <= TEMPORAL_LIMIT_NS);
            let Some(civil) = in_range else {
                return Err(VmBamlError::Io {
                    message: "civil time is outside the supported year range".to_string(),
                }
                .into());
            };
            let epoch_ns = js_bigint(&num_bigint::BigInt::from(civil))?;
            let utc = new_zoned_date_time(&temporal, &epoch_ns, "UTC")?
                .ok_or_else(|| unusable_temporal("Temporal rejected the UTC timezone"))?;
            let to_plain: Function = Reflect::get(&utc, &"toPlainDateTime".into())
                .map_err(|e| other("accessing toPlainDateTime", &e))?
                .dyn_into()
                .map_err(|e| other("toPlainDateTime is not a function", &e))?;
            let plain = to_plain
                .call0(&utc)
                .map_err(|e| other("calling toPlainDateTime", &e))?;
            let to_zoned: Function = Reflect::get(&plain, &"toZonedDateTime".into())
                .map_err(|e| other("accessing toZonedDateTime", &e))?
                .dyn_into()
                .map_err(|e| other("toZonedDateTime is not a function", &e))?;
            let options = Object::new();
            Reflect::set(
                &options,
                &"disambiguation".into(),
                &JsValue::from_str(&disambiguation),
            )
            .map_err(|e| other("setting disambiguation", &e))?;
            let Ok(zdt) = to_zoned.call2(&plain, &JsValue::from_str(&timezone), &options) else {
                return Ok(None);
            };
            let epoch: JsBigInt = Reflect::get(&zdt, &"epochNanoseconds".into())
                .map_err(|e| other("accessing epochNanoseconds", &e))?
                .dyn_into()
                .map_err(|e| other("epochNanoseconds is not a BigInt", &e))?;
            let decimal = epoch
                .to_string(10)
                .map_err(|e| other("stringifying epochNanoseconds", &e.into()))?;
            let parsed = num_bigint::BigInt::parse_bytes(String::from(decimal).as_bytes(), 10)
                .ok_or_else(|| unusable_temporal("could not parse epochNanoseconds"))?;
            Ok(Some(Arc::new(parsed)))
        })();
        match result {
            Ok(v) => SysOpOutput::ok(v),
            Err(e) => SysOpOutput::err(e),
        }
    }
}
