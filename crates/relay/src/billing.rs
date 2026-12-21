//! Pro subscriptions through Stripe.
//!
//! Stripe hosts checkout and the customer portal (cancel, refund requests, card
//! changes); the relay only listens to webhooks and turns paid periods into
//! signed licenses:
//!
//! - `checkout.session.completed` / `invoice.paid` → account active until the
//!   paid period ends (+3 days grace)
//! - `customer.subscription.deleted` → canceled; `charge.refunded` → refunded
//!
//! After checkout, Stripe sends the buyer to `/billing/license?session=…`,
//! which shows the license code to paste into the host app. Hosts renew it
//! automatically with `/billing/refresh`; the same code restores a new computer.

use ring::hmac;
use serde_json::Value;

use crate::license::{License, Signer, PRO_QUOTA_GB};
use crate::store::Store;

const TOLERANCE: i64 = 300;
const GRACE: i64 = 3 * 86_400;
/// First period before the invoice event arrives.
const FIRST_PERIOD: i64 = 35 * 86_400;

/// Checks the `Stripe-Signature` header (HMAC-SHA256 over `<t>.<body>`).
pub fn verify(secret: &str, header: &str, body: &[u8], now: i64) -> bool {
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", value)) => timestamp = value.parse::<i64>().ok(),
            Some(("v1", value)) => signatures.extend(hex::decode(value).ok()),
            _ => {}
        }
    }
    let Some(timestamp) = timestamp else { return false };
    if (now - timestamp).abs() > TOLERANCE {
        return false;
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let mut signed = format!("{timestamp}.").into_bytes();
    signed.extend_from_slice(body);
    signatures.iter().any(|signature| hmac::verify(&key, &signed, signature).is_ok())
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Applies one verified webhook event. Unknown events are ignored.
pub fn apply(store: &Store, event: &Value, now: i64) {
    let Some(id) = text(event, "id") else { return };
    if !store.first_time(id) {
        return;
    }
    let object = &event["data"]["object"];
    let customer = text(object, "customer");
    match text(event, "type").unwrap_or("") {
        "checkout.session.completed" => {
            let (Some(customer), Some(session)) = (customer, text(object, "id")) else { return };
            let account = store.account_for(customer);
            store.extend(&account, now + FIRST_PERIOD);
            store.remember_session(session, &account);
        }
        "invoice.paid" | "invoice.payment_succeeded" => {
            let Some(customer) = customer else { return };
            let end = object["lines"]["data"].as_array()
                .and_then(|lines| lines.iter().filter_map(|l| l["period"]["end"].as_i64()).max())
                .or_else(|| object["period_end"].as_i64())
                .unwrap_or(now + FIRST_PERIOD);
            let account = store.account_for(customer);
            store.extend(&account, end + GRACE);
        }
        "customer.subscription.deleted" => {
            if let Some(account) = customer.and_then(|c| store.customer_account(c)) {
                store.end(&account, "canceled", now);
            }
        }
        "charge.refunded" => {
            if let Some(account) = customer.and_then(|c| store.customer_account(c)) {
                store.end(&account, "refunded", now);
            }
        }
        _ => {}
    }
}

/// Current license for an active account.
pub fn issue(store: &Store, signer: &Signer, account: &str, now: i64) -> Option<String> {
    let state = store.account(account)?;
    (state.status == "active" && state.expires > now).then(|| signer.sign(&License {
        id: account.to_string(),
        plan: "pro".into(),
        quota_gb: PRO_QUOTA_GB,
        expires: state.expires,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sign(secret: &str, t: i64, body: &[u8]) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        let mut signed = format!("{t}.").into_bytes();
        signed.extend_from_slice(body);
        format!("t={t},v1={}", hex::encode(hmac::sign(&key, &signed).as_ref()))
    }

    #[test]
    fn webhook_signature() {
        let body = br#"{"id":"evt"}"#;
        let header = sign("whsec_x", 1_000, body);
        assert!(verify("whsec_x", &header, body, 1_100));
        assert!(!verify("whsec_y", &header, body, 1_100));
        assert!(!verify("whsec_x", &header, b"{}", 1_100));
        assert!(!verify("whsec_x", &header, body, 2_000));
        assert!(!verify("whsec_x", "v1=00", body, 1_000));
    }

    #[test]
    fn subscription_lifecycle() {
        let store = Store::open(None);
        let (_, signer) = Signer::generate();
        let now = 1_000_000;
        apply(&store, &json!({"id": "evt_1", "type": "checkout.session.completed",
            "data": {"object": {"id": "cs_1", "customer": "cus_9"}}}), now);
        let account = store.session_account("cs_1").unwrap();
        let token = issue(&store, &signer, &account, now).unwrap();
        let license = crate::license::verify(&signer.public_key(), &token, now).unwrap();
        assert_eq!((license.plan.as_str(), license.expires), ("pro", now + FIRST_PERIOD));
        // Renewal extends; a replayed event is ignored.
        let paid = json!({"id": "evt_2", "type": "invoice.paid",
            "data": {"object": {"customer": "cus_9", "lines": {"data": [{"period": {"end": now + 60 * 86_400}}]}}}});
        apply(&store, &paid, now);
        apply(&store, &paid, now);
        assert_eq!(store.account(&account).unwrap().expires, now + 60 * 86_400 + GRACE);
        apply(&store, &json!({"id": "evt_3", "type": "customer.subscription.deleted",
            "data": {"object": {"customer": "cus_9"}}}), now + 10);
        assert!(store.revoked(&account));
        assert!(issue(&store, &signer, &account, now + 10).is_none());
        // Paying again reactivates the same account (restores on a new computer).
        apply(&store, &json!({"id": "evt_4", "type": "invoice.paid",
            "data": {"object": {"customer": "cus_9", "period_end": now + 90 * 86_400}}}), now + 20);
        assert!(!store.revoked(&account) && issue(&store, &signer, &account, now + 20).is_some());
    }
}
