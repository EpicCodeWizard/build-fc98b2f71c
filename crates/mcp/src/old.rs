//! The tools of the version before: they still work, for one version, and are listed nowhere.

use proto::wire::Call;
use proto::*;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;

use crate::schema::{self, Object};
use crate::table::bad;
use crate::tools::{self, known, parse, phone_of};

const NAMES: [&str; 8] = ["act", "apps", "notifications", "logs", "files", "record", "diagnose", "device"];

pub fn is_old(name: &str, o: &Object) -> bool {
    NAMES.contains(&name) && (name != "device" || o.contains_key("action") && !o.contains_key("do"))
}

fn cmd<T: DeserializeOwned + JsonSchema>(name: &str, mut o: Object) -> Result<(Option<String>, T)> {
    let phone = phone_of(&mut o)?;
    known(&o, &schema::fields(&schema::of::<T>()), &format!("`{name}`"))?;
    Ok((phone, parse(o)?))
}

pub fn call(name: &str, mut o: Object) -> Result<Call> {
    Ok(match name {
        "act" => {
            let mut b = Object::new();
            for k in ["phone", "observe"] {
                b.extend(o.remove(k).map(|v| (k.to_string(), v)));
            }
            b.insert("actions".into(), vec![o].into());
            tools::batch(b)?
        }
        "diagnose" => Call::Diagnose { phone: phone_of(&mut o)? },
        "apps" => cmd(name, o).map(|(phone, cmd)| Call::Apps { phone, cmd })?,
        "notifications" => cmd(name, o).map(|(phone, cmd)| Call::Notifications { phone, cmd })?,
        "logs" => cmd(name, o).map(|(phone, cmd)| Call::Logs { phone, cmd })?,
        "files" => cmd(name, o).map(|(phone, cmd)| Call::Files { phone, cmd })?,
        "record" => cmd(name, o).map(|(phone, cmd)| Call::Record { phone, cmd })?,
        "device" => cmd(name, o).map(|(phone, cmd)| Call::Device { phone, cmd })?,
        _ => return Err(bad(format!("there is no tool `{name}`"))),
    })
}
