use core::fmt::Display;
use std::path::PathBuf;
use std::sync::{Arc, Once};

use either::Either;
use log::LevelFilter;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyList, PyString};
use pyo3_log::Logger;
use serde_pyobject::{from_pyobject, to_pyobject};

use ::kitoken::{Kitoken as Inner, SpecialTokenKind};

#[cfg(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[pyclass(module = "kitoken", subclass, weakref)]
#[derive(Debug)]
pub struct Kitoken {
    inner: Arc<Inner>,
}
#[pymethods]
impl Kitoken {
    #[new]
    #[pyo3(signature = (data, *, cache_capacity=Inner::DEFAULT_CACHE_CAPACITY))]
    pub fn new(data: &[u8], cache_capacity: usize, py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_slice(data).map(|t| t.with_cache_capacity(cache_capacity)))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[pyo3(signature = (text, encode_specials=Either::Left(false)))]
    pub fn encode<'a>(
        &self, text: Bound<'a, PyString>, encode_specials: Option<Either<bool, Vec<String>>>,
        py: Python<'a>,
    ) -> PyResult<Bound<'a, PyList>> {
        let text = text.extract::<&str>()?;
        let specials = convert_special_kinds(encode_specials).map_err(convert_error)?;
        py.detach(|| match specials {
            Either::Left(b) => self.inner.encode(text, b),
            Either::Right(v) => self.inner.encode(text, v),
        })
        .map_err(convert_error)
        .map(|tokens| PyList::new(py, tokens))
        .and_then(|texts| texts)
    }

    #[pyo3(signature = (text, encode_specials=Either::Left(false)))]
    pub fn encode_all<'a>(
        &self, text: Bound<'a, PyList>, encode_specials: Option<Either<bool, Vec<String>>>,
        py: Python<'a>,
    ) -> PyResult<Bound<'a, PyList>> {
        let text = text.extract::<Vec<String>>()?;
        let specials = convert_special_kinds(encode_specials).map_err(convert_error)?;
        py.detach(|| match specials {
            Either::Left(b) => text
                .iter()
                .map(|text| self.inner.encode(text, b))
                .collect::<Result<Vec<_>, _>>(),
            Either::Right(v) => text
                .iter()
                .map(|text| self.inner.encode(text, v.as_slice()))
                .collect::<Result<Vec<_>, _>>(),
        })
        .map_err(convert_error)
        .map(|tokens| PyList::new(py, tokens))
        .and_then(|texts| texts)
    }

    #[pyo3(signature = (tokens, decode_specials=Either::Left(false)))]
    pub fn decode<'a>(
        &self, tokens: Bound<'a, PyList>, decode_specials: Option<Either<bool, Vec<String>>>,
        py: Python<'a>,
    ) -> PyResult<Bound<'a, PyBytes>> {
        let tokens = tokens.extract::<Vec<u32>>()?;
        let specials = convert_special_kinds(decode_specials).map_err(convert_error)?;
        py.detach(|| match specials {
            Either::Left(b) => self.inner.decode(tokens, b),
            Either::Right(v) => self.inner.decode(tokens, v),
        })
        .map_err(convert_error)
        .map(|s| PyBytes::new(py, &s))
    }

    #[pyo3(signature = (tokens, decode_specials=Either::Left(false)))]
    pub fn decode_all<'a>(
        &self, tokens: Bound<'a, PyList>, decode_specials: Option<Either<bool, Vec<String>>>,
        py: Python<'a>,
    ) -> PyResult<Bound<'a, PyList>> {
        let tokens = tokens.extract::<Vec<Vec<u32>>>()?;
        let specials = convert_special_kinds(decode_specials).map_err(convert_error)?;
        py.detach(|| match specials {
            Either::Left(b) => tokens
                .into_iter()
                .map(|tokens| self.inner.decode(&tokens, b))
                .collect::<Result<Vec<_>, _>>(),
            Either::Right(v) => tokens
                .into_iter()
                .map(|tokens| self.inner.decode(&tokens, v.as_slice()))
                .collect::<Result<Vec<_>, _>>(),
        })
        .map_err(convert_error)
        .map(|texts| PyList::new(py, texts.iter().map(|s| PyBytes::new(py, s))))
        .and_then(|texts| texts)
    }

    pub fn definition<'a>(&self, py: Python<'a>) -> PyResult<Bound<'a, PyAny>> {
        to_pyobject(py, &self.inner.to_definition()).map_err(convert_error)
    }

    pub fn set_definition<'a>(
        &mut self, definition: Bound<'a, PyAny>, py: Python<'a>,
    ) -> PyResult<()> {
        let definition = from_pyobject(definition)?;
        self.inner = py
            .detach(|| Inner::from_definition(definition))
            .map(Arc::new)
            .map_err(convert_error)?;
        Ok(())
    }

    pub fn config<'a>(&self, py: Python<'a>) -> PyResult<Bound<'a, PyAny>> {
        to_pyobject(py, &self.inner.config()).map_err(convert_error)
    }

    pub fn set_config<'a>(&mut self, config: Bound<'a, PyAny>, py: Python<'a>) -> PyResult<()> {
        let mut definition = self.inner.to_definition();
        definition.config = from_pyobject(config)?;
        self.inner = py
            .detach(|| Inner::from_definition(definition))
            .map(Arc::new)
            .map_err(convert_error)?;
        Ok(())
    }

    pub fn meta<'a>(&self, py: Python<'a>) -> PyResult<Bound<'a, PyAny>> {
        to_pyobject(py, &self.inner.meta()).map_err(convert_error)
    }

    #[staticmethod]
    #[pyo3(signature = (path, *, cache_capacity=Inner::DEFAULT_CACHE_CAPACITY))]
    pub fn from_file(
        path: Bound<PyString>, cache_capacity: usize, py: Python<'_>,
    ) -> PyResult<Kitoken> {
        let mut path = PathBuf::from(path.extract::<&str>()?);
        if path.is_relative() {
            path = py
                .eval(c"__builtins__.__import__('os').path.realpath('__file__')", None, None)?
                .extract::<String>()?
                .parse::<PathBuf>()?
                .parent()
                .ok_or_else(|| PyValueError::new_err("no parent directory"))?
                .join(path);
        }
        if !path.exists() {
            return Err(PyValueError::new_err(
                ["file not found: ", &path.display().to_string()].concat(),
            ));
        }
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_file(path).map(|t| t.with_cache_capacity(cache_capacity)))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    pub fn to_file<'a>(&self, path: Bound<'a, PyString>, py: Python<'a>) -> PyResult<()> {
        let mut path = PathBuf::from(path.extract::<&str>()?);
        if path.is_relative() {
            path = py
                .eval(c"__builtins__.__import__('os').path.realpath('__file__')", None, None)?
                .extract::<String>()?
                .parse::<PathBuf>()?
                .parent()
                .ok_or_else(|| PyValueError::new_err("no parent directory"))?
                .join(path);
        }
        py.detach(|| self.inner.to_file(path)).map_err(convert_error)
    }

    pub fn to_bytes<'a>(&self, py: Python<'a>) -> Bound<'a, PyBytes> {
        PyBytes::new(py, &py.detach(|| self.inner.to_vec()))
    }

    #[staticmethod]
    pub fn from_sentencepiece(data: &[u8], py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_sentencepiece_slice(data))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_sentencepiece_file(path: &str, py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_sentencepiece_file(path))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_tiktoken(data: &[u8], py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_tiktoken_slice(data))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_tiktoken_file(path: &str, py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_tiktoken_file(path))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_tokenizers(data: &[u8], py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_tokenizers_slice(data))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_tokenizers_file(path: &str, py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_tokenizers_file(path))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_tekken(data: &[u8], py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_tekken_slice(data))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_tekken_file(path: &str, py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py
                .detach(|| Inner::from_tekken_file(path))
                .map(Arc::new)
                .map_err(convert_error)?,
        })
    }

    #[staticmethod]
    pub fn from_web(url: &str, py: Python<'_>) -> PyResult<Kitoken> {
        Ok(Kitoken {
            inner: py.detach(|| Inner::from_web(url)).map(Arc::new).map_err(convert_error)?,
        })
    }
}

#[pymodule]
fn kitoken(m: &Bound<'_, PyModule>) -> PyResult<()> {
    static INIT_LOGGER: Once = Once::new();
    INIT_LOGGER.call_once(|| {
        let _ = Logger::default()
            .filter(LevelFilter::Trace)
            .install()
            .map_err(|e| eprintln!("{}", e));
    });
    m.add_class::<Kitoken>()?;
    Ok(())
}

#[inline(never)]
fn convert_error(e: impl Display) -> PyErr {
    PyValueError::new_err(format!("{}", e))
}

#[inline(never)]
fn convert_special_kinds(
    s: Option<Either<bool, Vec<String>>>,
) -> Result<Either<bool, Vec<SpecialTokenKind>>, &'static str> {
    match s.unwrap_or(Either::Left(false)) {
        Either::Left(b) => Ok(Either::Left(b)),
        Either::Right(v) => {
            let v = v
                .iter()
                .map(|s| match s.as_str() {
                    "control" => Ok(SpecialTokenKind::Control),
                    "priority" => Ok(SpecialTokenKind::Priority),
                    "unknown" => Ok(SpecialTokenKind::Unknown),
                    _ => Err("invalid special token kind"),
                })
                .collect::<Result<Vec<_>, &'static str>>()?;
            Ok(Either::Right(v))
        }
    }
}
