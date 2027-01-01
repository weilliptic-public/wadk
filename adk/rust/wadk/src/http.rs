use crate::idempod::{request::OutcallRequest, response::OutcallResponse};
use crate::runtime::{get_length_prefixed_bytes_from_result, read_bytes_from_memory};
use rustc_hash::FxHashMap;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::HashMap;

#[link(wasm_import_module = "env")]
extern "C" {
    fn make_http_outcall(ptr: i32) -> i32;
}

/// Available HTTP methods
#[derive(Debug, Clone, Copy)]
pub enum HttpMethod {
    /// HTTP `GET`.
    Get,
    /// HTTP `POST`.
    Post,
    /// HTTP `PUT`.
    Put,
    /// HTTP `DELETE`.
    Delete,
    /// HTTP `PATCH`.
    Patch,
    /// HTTP `HEAD`.
    Head,
}

impl std::fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Head => "HEAD",
        })
    }
}

/// HTTP client for making outcalls from inside of the WeilApplet.
#[derive(Debug, Clone, Copy)]
pub struct HttpClient;

impl HttpClient {
    /// Creates a new `HttpClient`.
    pub fn new() -> Self {
        HttpClient
    }

    /// Constructs the `RequestBuilder` with the provided method and url.
    pub fn request(url: &str, method: HttpMethod) -> RequestBuilder {
        RequestBuilder {
            error: None,
            url: url.to_string(),
            method,
            headers: FxHashMap::default(),
            body: None,
            query_params: Vec::default(),
        }
    }
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new()
    }
}

/// A builder to construct the properties of a Request.
pub struct RequestBuilder {
    url: String,
    method: HttpMethod,
    headers: FxHashMap<String, String>,
    body: Option<String>,
    query_params: Vec<(String, String)>,
    /// Set when building the request failed (e.g. a body that cannot be
    /// serialized); reported by [`RequestBuilder::send`].
    error: Option<String>,
}

// Header values and bodies routinely carry credentials, so only header names
// and whether a body is set are printed.
impl std::fmt::Debug for RequestBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestBuilder")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("has_body", &self.body.is_some())
            .field("query_params", &self.query_params)
            .field("error", &self.error)
            .finish()
    }
}

impl RequestBuilder {
    /// The request [`RequestBuilder::send`] makes, or the error it reports if
    /// building the request failed. For `__private::http`.
    pub(crate) fn into_outcall_request(self) -> Result<OutcallRequest, anyhow::Error> {
        if let Some(err) = self.error {
            return Err(anyhow::Error::msg(err));
        }

        Ok(OutcallRequest {
            url: self.url,
            method: self.method.to_string(),
            headers: self.headers,
            body: self.body,
            query_params: self.query_params,
        })
    }

    /// Add a set of Headers to the existing ones on this `RequestBuilder`.
    /// The headers will be merged in to any already set.
    pub fn headers(mut self, headers: HashMap<String, String>) -> RequestBuilder {
        let existing_headers = &mut self.headers;

        for (header_name, header_value) in headers {
            existing_headers.insert(header_name, header_value);
        }

        self
    }

    /// Modifies the URL of this request, adding the parameters provided.
    pub fn query(mut self, query_params: Vec<(String, String)>) -> RequestBuilder {
        for entry in query_params {
            self.query_params.push(entry);
        }

        self
    }

    /// Set the request body as raw text.
    pub fn body(mut self, body: String) -> RequestBuilder {
        self.body = Some(body);

        self
    }

    /// Set the request body to the JSON serialization of `json` and set Content-Type to application/json.
    /// If serialization fails, the error is reported by [`RequestBuilder::send`].
    pub fn json<T>(mut self, json: &T) -> RequestBuilder
    where
        T: Serialize + ?Sized,
    {
        match serde_json::to_string(json) {
            Ok(serialized_body) => self.body = Some(serialized_body),
            Err(err) => {
                self.error = Some(format!("request body could not be serialized: {}", err));
                return self;
            }
        }

        self.headers
            .insert("Content-Type".to_string(), "application/json".to_string());

        self
    }

    /// Set the request body as form data.
    /// This will URL-encode the provided key-value pairs and set Content-Type to application/x-www-form-urlencoded.
    pub fn form(mut self, form_data: HashMap<String, String>) -> RequestBuilder {
        let encoded_data = form_data
            .iter()
            .map(|(key, value)| format!("{}={}", Self::url_encode(key), Self::url_encode(value)))
            .collect::<Vec<_>>()
            .join("&");

        self.body = Some(encoded_data);

        self.headers.insert(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        );

        self
    }

    /// URL encode a string according to RFC 3986.
    /// This is used internally by the form() method.
    fn url_encode(input: &str) -> String {
        input
            .chars()
            .map(|c| match c {
                // Unreserved characters (don't need encoding)
                'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => c.to_string(),
                // Space becomes +
                ' ' => "+".to_string(),
                // Everything else gets percent-encoded
                _ => {
                    let mut buf = [0; 4];
                    let encoded_char = c.encode_utf8(&mut buf);
                    encoded_char
                        .bytes()
                        .map(|b| format!("%{:02X}", b))
                        .collect()
                }
            })
            .collect()
    }

    /// Sends it to the target URL, returning a `HttpResponse`.
    ///
    /// # Errors
    /// If building the request failed (see [`RequestBuilder::json`]), the
    /// outcall fails, or the host response cannot be decoded.
    pub fn send(self) -> Result<HttpResponse, anyhow::Error> {
        if let Some(err) = self.error {
            return Err(anyhow::Error::msg(err));
        }

        let args = OutcallRequest {
            url: self.url,
            method: self.method.to_string(),
            headers: self.headers,
            body: self.body,
            query_params: self.query_params,
        };

        let args_buf = get_length_prefixed_bytes_from_result(Ok(args));
        // SAFETY: `args_buf` is a live length-prefixed buffer that outlives this
        // synchronous host call, and `make_http_outcall` only reads from it.
        let result_ptr = unsafe { make_http_outcall(args_buf.as_ptr() as i32) };
        // SAFETY: `result_ptr` was just returned by the host import called above.
        let serialized_result = unsafe { read_bytes_from_memory(result_ptr) }?;
        let response: OutcallResponse = serde_json::from_str(&serialized_result)?;
        Ok(HttpResponse {
            status: response.status,
            body: response.body,
        })
    }
}

/// Response from the HTTP outcall request.
/// This is returned from the `send` method on `RequestBuilder`.
#[derive(Debug, Serialize, Deserialize)]
pub struct HttpResponse {
    status: u16,
    body: String,
}

impl HttpResponse {
    /// Get the HTTP status code of the response.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Get the full response text.
    pub fn text(self) -> String {
        self.body
    }

    /// Try to deserialize the response body as JSON.
    pub fn json<T: DeserializeOwned>(self) -> Result<T, anyhow::Error> {
        let resp = serde_json::from_str::<T>(&self.body)?;

        Ok(resp)
    }
}
