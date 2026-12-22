//! What a message to a channel may carry: the upload limit, the larger of
//! what the account's Nitro and the server's boosts allow, and the text limit.

use crate::{
   FromJson,
   sunbird::plugin::discord::get,
};

const MIB: u64 = 1 << 20;
/// Without Nitro or boosts.
const FREE: u64 = 10 * MIB;

#[derive(sunbird_sdk::FromJson)]
struct Account {
   premium_type: Option<u64>,
}

#[derive(sunbird_sdk::FromJson)]
struct Guild {
   premium_tier: Option<u64>,
}

pub struct Limits {
   /// The largest file, in bytes.
   pub upload:     u64,
   /// The longest text, in characters.
   pub characters: usize,
}

/// The limits in `guild` (None in DMs). A positive `override_mib` replaces
/// the upload limit Discord reports.
pub async fn limits(guild: Option<u64>, override_mib: f64) -> Limits {
   let account = fetch::<Account>("/users/@me".to_owned())
      .await
      .and_then(|account| account.premium_type);
   let upload = if let Some(mib) = mib(override_mib) {
      mib * MIB
   } else {
      let server = if let Some(guild) = guild {
         fetch::<Guild>(format!("/guilds/{guild}"))
            .await
            .and_then(|guild| guild.premium_tier)
      } else {
         None
      };
      for_account(account).max(for_server(server))
   };
   Limits {
      upload,
      // Only full Nitro doubles the message length.
      characters: if account == Some(2) { 4000 } else { 2000 },
   }
}

async fn fetch<T: FromJson>(path: String) -> Option<T> {
   let response = get(path).await.ok()?;
   if response.status != 200 {
      return None;
   }
   T::parse(&response.body)
}

/// What `premium_type` allows: Nitro Classic and Basic 50 MiB, Nitro 500 MiB.
const fn for_account(premium_type: Option<u64>) -> u64 {
   match premium_type {
      Some(1 | 3) => 50 * MIB,
      Some(2) => 500 * MIB,
      _ => FREE,
   }
}

/// What a server's boost level allows.
const fn for_server(premium_tier: Option<u64>) -> u64 {
   match premium_tier {
      Some(2) => 50 * MIB,
      Some(3) => 100 * MIB,
      _ => FREE,
   }
}

/// The override setting as whole MiB, None when it is off.
fn mib(setting: f64) -> Option<u64> {
   if !setting.is_finite() || setting < 1.0 {
      return None;
   }
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "positive and capped first"
   )]
   let mib = setting.min(1024.0 * 1024.0).floor() as u64;
   Some(mib)
}
