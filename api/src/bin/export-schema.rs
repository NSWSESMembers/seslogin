use anyhow::Result;
use async_graphql::SDLExportOptions;
use std::sync::Arc;

use seslogin::app;
use seslogin::graphql;
use seslogin::mockdb;
use seslogin::mockmail;
use seslogin::mockqueue;
use seslogin::mockrealtime;
use seslogin::server_secret::ServerSecret;

#[tokio::main]
async fn main() -> Result<()> {
    let key = ServerSecret::new("schema-export");
    let db = mockdb::Handler::new();
    // Nothing here dispatches anything; the mocks keep schema export off the network.
    let app = Arc::new(app::new(
        db,
        key,
        0,
        mockqueue::Handler::new(),
        mockmail::Handler::new(),
        mockrealtime::Handler::new("schema-export"),
    ));
    let webauthn = Arc::new(app::build_webauthn()?);
    let schema = graphql::build_schema(app, webauthn);

    // Sorted, so that which module a root field's resolver lives in doesn't show up here.
    let options = SDLExportOptions::new().sorted_fields();
    print!("{}", schema.sdl_with_options(options));

    Ok(())
}
