//! JSON as Effect's `Schema` encoding and JavaScript's `JSON.stringify` write it, where serde's defaults differ: numbers
//! (`js_number`), absent against `null` (`nullable`), and single literals ([`literal!`](crate::literal)).

/// `Schema.Finite` numbers as JavaScript writes them (ECMA-262 `Number::toString`): `3`, not serde's `3.0`; `1e+21`,
/// not `1e21`; `0.000001`, not `1e-6`. Reads any JSON number.
pub mod js_number {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// The text JavaScript gives `v` (finite; `-0` is `0`, as `JSON.stringify` writes it).
    pub fn text(v: f64) -> String {
        if v == 0.0 {
            return "0".into();
        }
        if !v.is_finite() {
            // JSON.stringify writes NaN and the infinities as null; Schema.Finite never has them.
            return "null".into();
        }
        // Rust's `{:e}` is the shortest text that reads back as `v`, as JavaScript's is: `d.ddde±x`.
        let sci = format!("{:e}", v.abs());
        let (mantissa, exp) = sci.split_once('e').expect("LowerExp has an exponent");
        let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
        let k = digits.len() as i32;
        let n = exp.parse::<i32>().expect("LowerExp's exponent") + 1;
        let mut out = String::new();
        if v < 0.0 {
            out.push('-');
        }
        if k <= n && n <= 21 {
            out.push_str(&digits);
            out.extend(std::iter::repeat_n('0', (n - k) as usize));
        } else if 0 < n && n <= 21 {
            out.push_str(&digits[..n as usize]);
            out.push('.');
            out.push_str(&digits[n as usize..]);
        } else if -6 < n && n <= 0 {
            out.push_str("0.");
            out.extend(std::iter::repeat_n('0', (-n) as usize));
            out.push_str(&digits);
        } else {
            out.push_str(&digits[..1]);
            if k > 1 {
                out.push('.');
                out.push_str(&digits[1..]);
            }
            out.push('e');
            out.push(if n > 0 { '+' } else { '-' });
            out.push_str(&(n - 1).abs().to_string());
        }
        out
    }

    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        // Whole numbers that fit go through serde as integers; the rest as their JavaScript text, verbatim.
        if v.fract() == 0.0 && v.abs() < 9.007_199_254_740_992e15 {
            return s.serialize_i64(*v as i64);
        }
        let raw = serde_json::value::RawValue::from_string(text(*v))
            .map_err(serde::ser::Error::custom)?;
        raw.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        f64::deserialize(d)
    }

    /// An `f64` written by [`serialize`], for the places serde's `with` can't reach (in a `Vec`, an `Option`).
    struct Js<'a>(&'a f64);

    impl Serialize for Js<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            serialize(self.0, s)
        }
    }

    /// `Schema.NullOr(Schema.Finite)`.
    pub mod option {
        use serde::{Deserialize, Deserializer, Serializer};

        pub fn serialize<S: Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
            match v {
                Some(v) => super::serialize(v, s),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
            Option::<f64>::deserialize(d)
        }
    }

    /// `Schema.optional(Schema.NullOr(Schema.Finite))`: absent is `None` (with `#[serde(default)]`), null `Some(None)`.
    pub mod nullable {
        use serde::{Deserialize, Deserializer, Serializer};

        pub fn serialize<S: Serializer>(v: &Option<Option<f64>>, s: S) -> Result<S::Ok, S::Error> {
            match v {
                Some(Some(v)) => super::serialize(v, s),
                _ => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Option<f64>>, D::Error> {
            Option::<f64>::deserialize(d).map(Some)
        }
    }

    /// `Schema.Array(Schema.Finite)`.
    pub mod vec {
        use serde::ser::SerializeSeq;
        use serde::{Deserialize, Deserializer, Serializer};

        pub fn serialize<S: Serializer>(v: &[f64], s: S) -> Result<S::Ok, S::Error> {
            let mut seq = s.serialize_seq(Some(v.len()))?;
            for n in v {
                seq.serialize_element(&super::Js(n))?;
            }
            seq.end()
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f64>, D::Error> {
            Vec::<f64>::deserialize(d)
        }
    }
}

/// An object's keys in the order JavaScript keeps them: the array indices (`"0"`, `"7"`, not `"07"` or `"-1"`) first,
/// in numeric order, then the others in the order they were set. Only the object's own keys: what is in it is as given.
pub fn js_key_order(value: serde_json::Value) -> serde_json::Value {
    fn index(key: &str) -> Option<u32> {
        let n: u32 = key.parse().ok()?;
        (n != u32::MAX && n.to_string() == key).then_some(n)
    }
    match value {
        serde_json::Value::Object(map) => {
            let (mut indices, others): (Vec<_>, Vec<_>) =
                map.into_iter().partition(|(k, _)| index(k).is_some());
            indices.sort_by_key(|(k, _)| index(k));
            serde_json::Value::Object(indices.into_iter().chain(others).collect())
        }
        other => other,
    }
}

/// An optional key's value, whatever it is (`null` included): `Schema.optionalKey(Schema.Unknown)`, where `null` is a
/// value. Use with `#[serde(default, deserialize_with = "json::present", skip_serializing_if = "Option::is_none")]`.
pub fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// A required `Schema.NullOr(…)`: the key must be there (serde reads a missing `Option` as `None` unless its field has
/// a `deserialize_with`). Use with `#[serde(deserialize_with = "json::required")]`.
pub fn required<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(d)
}

/// `Schema.NonEmptyArray(…)`: a list that has at least one element.
pub fn non_empty<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    let list = <Vec<T> as serde::Deserialize>::deserialize(d)?;
    if list.is_empty() {
        return Err(serde::de::Error::invalid_length(0, &"at least one element"));
    }
    Ok(list)
}

/// An optional `Schema.NonEmptyArray(…)`.
pub fn non_empty_option<'de, D, T>(d: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    non_empty(d).map(Some)
}

/// `Schema.optional(Schema.NullOr(…))`: an absent key is `None`, `null` is `Some(None)`. Use with
/// `#[serde(default, deserialize_with = "nullable::deserialize", skip_serializing_if = "Option::is_none")]`.
pub mod nullable {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// A zero-sized type for one literal of the contract (`Schema.Literal("task")`): it writes the literal and reads only
/// it. `literal!(Task, str, "task")`, `literal!(N1, i64, 1)`, `literal!(True, bool, true)`.
#[macro_export]
macro_rules! literal {
    ($name:ident, str, $v:expr) => {
        #[doc = concat!("The literal `", stringify!($v), "`.")]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        pub struct $name;

        impl $name {
            pub const VALUE: &'static str = $v;
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str($v)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> serde::de::Visitor<'de> for V {
                    type Value = $name;
                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        write!(f, "{:?}", $v)
                    }
                    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<$name, E> {
                        if v == $v {
                            Ok($name)
                        } else {
                            Err(E::invalid_value(serde::de::Unexpected::Str(v), &self))
                        }
                    }
                }
                d.deserialize_str(V)
            }
        }
    };
    ($name:ident, i64, $v:expr) => {
        #[doc = concat!("The literal `", stringify!($v), "`.")]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        pub struct $name;

        impl $name {
            pub const VALUE: i64 = $v;
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_i64($v)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let n = f64::deserialize(d)?;
                if n == $v as f64 {
                    Ok($name)
                } else {
                    Err(serde::de::Error::invalid_value(
                        serde::de::Unexpected::Float(n),
                        &stringify!($v),
                    ))
                }
            }
        }
    };
    ($name:ident, bool, $v:expr) => {
        #[doc = concat!("The literal `", stringify!($v), "`.")]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        pub struct $name;

        impl $name {
            pub const VALUE: bool = $v;
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_bool($v)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let b = bool::deserialize(d)?;
                if b == $v {
                    Ok($name)
                } else {
                    Err(serde::de::Error::invalid_value(
                        serde::de::Unexpected::Bool(b),
                        &stringify!($v),
                    ))
                }
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use serde::Serialize;

    #[derive(Serialize)]
    struct N(#[serde(with = "super::js_number")] f64);

    #[test]
    fn numbers_as_javascript_writes_them() {
        let text = |v: f64| serde_json::to_string(&N(v)).unwrap();
        // Each beside what `String(v)` gives in Node.
        for (v, js) in [
            (1.0, "1"),
            (-0.0, "0"),
            (0.5, "0.5"),
            (1.25, "1.25"),
            (12345678.0, "12345678"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.5e300, "1.5e+300"),
            (-1.7976931348623157e308, "-1.7976931348623157e+308"),
            (0.000001, "0.000001"),
            (0.0000012345, "0.0000012345"),
            (1e-7, "1e-7"),
            (1.2345e-7, "1.2345e-7"),
            (5e-324, "5e-324"),
            (4.069163813246119e33, "4.069163813246119e+33"),
            (-3.5, "-3.5"),
            (9007199254740993.0, "9007199254740992"),
        ] {
            assert_eq!(text(v), js, "{v:e}");
        }
    }
}
