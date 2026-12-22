use crate::runtime::{get_length_prefixed_bytes_from_string, read_bytes_from_memory};
use serde::{Deserialize, Serialize};

// Updated external function declarations to match new parameter structure
#[link(wasm_import_module = "env")]
extern "C" {
    fn salesforce_crud(params: i32) -> i32;
    fn salesforce_soql_query(params: i32) -> i32;
    fn salesforce_describe_object(params: i32) -> i32;
}

// These structs need to match exactly with the host side
/// Salesforce credentials sent to the host with each Salesforce request.
#[derive(Serialize, Deserialize)]
pub struct SalesforceCredentials {
    /// OAuth client (consumer) ID of the Salesforce connected app.
    pub client_id: String,
    /// OAuth client (consumer) secret of the Salesforce connected app.
    pub client_secret: String,
    /// Salesforce username.
    pub username: String,
    /// Salesforce password.
    pub password: String,
    /// Salesforce security token for the user.
    pub security_token: String,
}

impl std::fmt::Debug for Salesforce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Salesforce")
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("security_token", &"<redacted>")
            .finish()
    }
}

impl std::fmt::Debug for SalesforceCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SalesforceCredentials")
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("security_token", &"<redacted>")
            .finish()
    }
}

/// Parameters for a Salesforce CRUD host call (see [`Salesforce::call_salesforce_crud`]).
#[derive(Debug, Serialize, Deserialize)]
pub struct SalesforceCrudParams {
    /// Credentials used to authenticate the request.
    pub credentials: SalesforceCredentials,
    /// Salesforce object API name (e.g. "Account").
    pub object: String,
    /// Record ID for read/update/delete operations (empty for create).
    pub record_id: String,
    /// JSON string of field names and values.
    pub fields: String,
    /// CRUD operation to perform.
    pub operation: CrudOperation,
}

/// Parameters for a Salesforce SOQL query host call (see [`Salesforce::call_salesforce_soql_query`]).
#[derive(Debug, Serialize, Deserialize)]
pub struct SalesforceQueryParams {
    /// Credentials used to authenticate the request.
    pub credentials: SalesforceCredentials,
    /// SOQL query string to execute.
    pub soql_query: String,
}

/// Parameters for a Salesforce describe-object host call (see [`Salesforce::call_salesforce_describe_object`]).
#[derive(Debug, Serialize, Deserialize)]
pub struct SalesforceDescribeParams {
    /// Credentials used to authenticate the request.
    pub credentials: SalesforceCredentials,
    /// Salesforce object API name to describe.
    pub object: String,
}

/// CRUD operation to perform on a Salesforce record; serialized in lowercase.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CrudOperation {
    /// Create a new record.
    Create,
    /// Read an existing record.
    Read,
    /// Update an existing record.
    Update,
    /// Delete an existing record.
    Delete,
}

/// Salesforce client that performs CRUD, SOQL query and describe operations through WeilChain host calls.
pub struct Salesforce {
    /// OAuth client (consumer) ID of the Salesforce connected app.
    pub client_id: String,
    /// OAuth client (consumer) secret of the Salesforce connected app.
    pub client_secret: String,
    /// Salesforce username.
    pub username: String,
    /// Salesforce password.
    pub password: String,
    /// Salesforce security token for the user.
    pub security_token: String,
}

impl Salesforce {
    /// Creates a SalesforceCredentials struct from the client's stored credentials.
    /// This is a convenience method to avoid code duplication across API calls.
    ///
    /// # Returns
    /// A SalesforceCredentials struct populated with this client's credentials
    fn get_credentials(&self) -> SalesforceCredentials {
        SalesforceCredentials {
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.clone(),
            username: self.username.clone(),
            password: self.password.clone(),
            security_token: self.security_token.clone(),
        }
    }

    /// Performs CRUD operations on Salesforce objects.
    ///
    /// # Parameters
    /// * `object` - Salesforce object API name (e.g., "Account", "Contact")
    /// * `record_id` - Record ID for read/update/delete operations (use empty string for create)
    /// * `fields` - JSON string containing field names and values
    /// * `operation` - The CRUD operation to perform
    ///
    /// # Returns
    /// * `Ok(String)` - JSON response from Salesforce API
    /// * `Err(anyhow::Error)` - Error if operation fails
    ///
    /// # Example
    /// ```no_run
    /// # use weil_rs::crm::{CrudOperation, Salesforce};
    /// # fn example(client: &Salesforce) -> anyhow::Result<()> {
    /// let result = client.call_salesforce_crud(
    ///     "Account",
    ///     "001XXXXXXXXXXXXXXX",
    ///     r#"{"Name": "Updated Account Name"}"#,
    ///     CrudOperation::Update
    /// )?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn call_salesforce_crud(
        &self,
        object: &str,
        record_id: &str,
        fields: &str,
        operation: CrudOperation,
    ) -> Result<String, anyhow::Error> {
        let params = SalesforceCrudParams {
            credentials: self.get_credentials(),
            object: object.to_string(),
            record_id: record_id.to_string(),
            fields: fields.to_string(),
            operation, // Direct enum, no serialization
        };

        let params_json = serde_json::to_string(&params)?;
        let raw_params = get_length_prefixed_bytes_from_string(&params_json, 0);

        // SAFETY: `raw_params` is a live length-prefixed buffer that outlives this
        // synchronous host call, and `salesforce_crud` only reads from it.
        let ptr = unsafe { salesforce_crud(raw_params.as_ptr() as _) };

        // SAFETY: `ptr` was just returned by the host import called above.
        let result = unsafe { read_bytes_from_memory(ptr) }?;
        Ok(result)
    }

    /// Executes a SOQL (Salesforce Object Query Language) query.
    ///
    /// # Parameters
    /// * `soql_query` - The SOQL query string to execute
    ///
    /// # Returns
    /// * `Ok(String)` - JSON response containing query results
    /// * `Err(anyhow::Error)` - Error if query fails
    ///
    /// # Example
    /// ```no_run
    /// # use weil_rs::crm::Salesforce;
    /// # fn example(client: &Salesforce) -> anyhow::Result<()> {
    /// let result = client.call_salesforce_soql_query(
    ///     "SELECT Id, Name FROM Account LIMIT 10"
    /// )?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn call_salesforce_soql_query(&self, soql_query: &str) -> Result<String, anyhow::Error> {
        let params = SalesforceQueryParams {
            credentials: self.get_credentials(),
            soql_query: soql_query.to_string(),
        };

        let params_json = serde_json::to_string(&params)?;
        let raw_params = get_length_prefixed_bytes_from_string(&params_json, 0);

        // SAFETY: `raw_params` is a live length-prefixed buffer that outlives this
        // synchronous host call, and `salesforce_soql_query` only reads from it.
        let ptr = unsafe { salesforce_soql_query(raw_params.as_ptr() as _) };

        // SAFETY: `ptr` was just returned by the host import called above.
        let result = unsafe { read_bytes_from_memory(ptr) }?;
        Ok(result)
    }

    /// Retrieves metadata and schema information for a Salesforce object.
    /// This includes field definitions, relationships, permissions, etc.
    ///
    /// # Parameters
    /// * `object` - Salesforce object API name to describe
    ///
    /// # Returns
    /// * `Ok(String)` - JSON response containing object metadata
    /// * `Err(anyhow::Error)` - Error if describe operation fails
    ///
    /// # Example
    /// ```no_run
    /// # use weil_rs::crm::Salesforce;
    /// # fn example(client: &Salesforce) -> anyhow::Result<()> {
    /// let metadata = client.call_salesforce_describe_object("Account")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn call_salesforce_describe_object(&self, object: &str) -> Result<String, anyhow::Error> {
        let params = SalesforceDescribeParams {
            credentials: self.get_credentials(),
            object: object.to_string(), // Changed from object_name
        };

        let params_json = serde_json::to_string(&params)?;
        let raw_params = get_length_prefixed_bytes_from_string(&params_json, 0);

        // SAFETY: `raw_params` is a live length-prefixed buffer that outlives this
        // synchronous host call, and `salesforce_describe_object` only reads from it.
        let ptr = unsafe { salesforce_describe_object(raw_params.as_ptr() as _) };

        // SAFETY: `ptr` was just returned by the host import called above.
        let result = unsafe { read_bytes_from_memory(ptr) }?;
        Ok(result)
    }
}
