use axum::extract::Path;
use topos_api::{
    AcceptInvitation, Account, CodeRequest, SignIn, SignInCodeChallenge, SignOut, User,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::App;
use crate::request::{ApiResponse, HandlerResult, Nothing};
use crate::session::{Anonymous, SignedIn, cookie};

pub fn routes() -> OpenApiRouter<App> {
    OpenApiRouter::new()
        .routes(routes!(request_code))
        .routes(routes!(sign_in))
        .routes(routes!(sign_out))
        .routes(routes!(account))
        .routes(routes!(join))
        .routes(routes!(decline))
}

/// Mail a sign-in code to a member or invited address.
///
/// Unknown addresses receive the same 202 response and timing with no mail sent.
/// Returns 503 for every address if the mail server is unreachable. Limited to
/// four codes per address in 10 minutes.
#[utoipa::path(post, path = "/sign-in-codes", operation_id = "createSignInCode", tag = "sign-in",
    security(()), request_body = CodeRequest, responses((status = 202, body = SignInCodeChallenge)))]
async fn request_code(asked: Anonymous<CodeRequest>) -> HandlerResult {
    // Check mail reachability first so outages return 503 uniformly without consuming a code.
    asked.app.mail.check().await?;
    let email = asked.input.email.clone();
    let (sent, digits) = asked.app.store.request_code(&email).await?;
    if let Some(digits) = digits {
        let text = format!(
            "{digits} is your code to sign in to Topos.\n\n\
             It works for 10 minutes. If you did not ask for it, someone typed your address: \
             without the code they get nowhere.\n"
        );
        let mail = asked.app.mail.clone();
        // Send asynchronously so response timing does not reveal membership.
        tokio::spawn(async move {
            mail.send(email.as_str(), "Your Topos code", text).await;
        });
    }
    Ok(asked.reply(&sent))
}

/// Start a browser session with a sign-in code.
///
/// Creates an account for a newly invited address. Codes expire after 10 minutes
/// or five attempts; wrong or expired codes return 422 on `code`. Sessions expire
/// after 30 days without use. The `__Host-` cookie is `Secure` and `HttpOnly`, so
/// HTTPS is required except on localhost.
#[utoipa::path(post, path = "/sessions", operation_id = "createSession", tag = "sign-in",
    security(()), request_body = SignIn, responses((status = 200, body = Account)))]
async fn sign_in(asked: Anonymous<SignIn>) -> HandlerResult {
    let store = &asked.app.store;
    let secret = store.sign_in(&asked.input).await?;
    let session = store.authenticate_session(&secret).await?;
    asked.context.set_caller(session.attribution());
    let account = store.account(&session).await?;
    Ok(asked.reply(&account).with_cookie(cookie(&secret)))
}

/// End this browser session, or all sessions of the account.
#[utoipa::path(delete, path = "/sessions/current", operation_id = "deleteCurrentSession", tag = "sign-in",
    security(("session" = [])), params(SignOut), responses((status = 204)))]
async fn sign_out(asked: SignedIn<SignOut>) -> HandlerResult {
    let SignOut { everywhere } = asked.input;
    asked.app.store.sign_out(&asked.session, everywhere).await?;
    Ok(asked.reply(&()).with_cookie(cookie("")))
}

/// Return the signed-in account, its workspaces, and pending invitations.
///
/// One account spans all workspaces. Only `topos-server create-workspace` creates
/// workspaces.
#[utoipa::path(get, path = "/account", operation_id = "getAccount", tag = "account",
    security(("session" = [])), responses((status = 200, body = Account)))]
async fn account(asked: SignedIn<Nothing>) -> HandlerResult {
    let account = asked.app.store.account(&asked.session).await?;
    Ok(asked.reply(&account))
}

/// Accept a workspace invitation and return the member record.
///
/// Returns 422 on `workspaceSlug` if the invitation expired or is for another address.
/// A former member who comes back gets the role from the new invitation.
#[utoipa::path(post, path = "/account/memberships",
    operation_id = "acceptInvitation", tag = "account", security(("session" = [])),
    request_body = AcceptInvitation,
    extensions(("x-problem-types" = json!(["name-taken"]))),
    responses((status = 201, body = User)))]
async fn join(asked: SignedIn<AcceptInvitation>) -> HandlerResult {
    let SignedIn {
        input,
        session,
        app,
        location,
        ..
    } = asked;
    let joined = app.store.join(&session, input).await?;
    Ok(ApiResponse::from(joined).located(location.as_ref()))
}

/// Decline a workspace invitation.
///
/// Returns 404 if the invitation expired or belongs to another address.
#[utoipa::path(delete, path = "/account/invitations/{workspaceSlug}",
    operation_id = "declineInvitation", tag = "account", security(("session" = [])),
    responses((status = 204)))]
async fn decline(Path(workspace): Path<String>, asked: SignedIn<Nothing>) -> HandlerResult {
    let declined = asked.app.store.decline(&asked.session, &workspace).await?;
    Ok(ApiResponse::from(declined))
}
