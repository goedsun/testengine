use anyhow::{bail, Error, Result};
use rust_decimal::{prelude::Zero, Decimal};
use serde::de::Error as _;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use transaction_record_csv::{TransactionRecordFromCsv, TransactionType};

pub type ClientId = u16;
pub type TxId = u32;

/// Represents a transaction record.
///
/// Different types of transactions with corresponding fields supported
/// for each transaction type are defined here. In this case, all the type
/// check are done at the application interface level. The application
/// can focus more on the business logic.
///
/// However, custom deserializer is required to handle the enum tag, because
/// the serde & csv crates does not support tagged enum deserialization for
/// csv records.
///
#[derive(Debug)]
pub enum TransactionRecord {
    Deposit {
        tx: TxId,
        client: ClientId,
        amount: Decimal,
    },
    Withdrawal {
        tx: TxId,
        client: ClientId,
        amount: Decimal,
    },
    Dispute {
        tx: TxId,
        client: ClientId,
    },
    Resolve {
        tx: TxId,
        client: ClientId,
    },
    Chargeback {
        tx: TxId,
        client: ClientId,
    },
}

impl TryFrom<TransactionRecordFromCsv> for TransactionRecord {
    type Error = Error;

    fn try_from(value: TransactionRecordFromCsv) -> Result<Self, Self::Error> {
        let TransactionRecordFromCsv {
            r#type: tx_type,
            client,
            tx,
            amount,
        } = value;

        Ok(match tx_type {
            TransactionType::Deposit | TransactionType::Withdrawal => {
                let Some(amount) = amount else {
                    bail!("missing `amount` in transaction: {tx}");
                };
                if amount.is_sign_negative() | amount.is_zero() {
                    bail!("invalid `amount` value {amount} in transaction: {tx}");
                }
                match tx_type {
                    TransactionType::Deposit => TransactionRecord::Deposit { tx, client, amount },
                    TransactionType::Withdrawal => {
                        TransactionRecord::Withdrawal { tx, client, amount }
                    }
                    _ => unreachable!("safe to do it here"),
                }
            }
            TransactionType::Dispute | TransactionType::Resolve | TransactionType::Chargeback => {
                if amount.is_some() {
                    bail!("unexpected `amount` in transaction: {tx}");
                }
                match tx_type {
                    TransactionType::Dispute => TransactionRecord::Dispute { tx, client },
                    TransactionType::Resolve => TransactionRecord::Resolve { tx, client },
                    TransactionType::Chargeback => TransactionRecord::Chargeback { tx, client },
                    _ => unreachable!("safe to do it here"),
                }
            }
        })
    }
}

impl<'a> Deserialize<'a> for TransactionRecord {
    fn deserialize<D: Deserializer<'a>>(deserializer: D) -> Result<Self, D::Error> {
        let record = TransactionRecordFromCsv::deserialize(deserializer)?;
        record.try_into().map_err(D::Error::custom)
    }
}

mod transaction_record_csv {
    use super::*;

    #[derive(Deserialize)]
    pub struct TransactionRecordFromCsv {
        #[serde(rename = "type")]
        pub r#type: TransactionType,
        pub client: ClientId,
        pub tx: TxId,
        #[serde(deserialize_with = "deserialize_opt_decimal_with_round_dp_four")]
        pub amount: Option<Decimal>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum TransactionType {
        Deposit,
        Withdrawal,
        Dispute,
        Resolve,
        Chargeback,
    }

    fn deserialize_opt_decimal_with_round_dp_four<'de, D>(
        deserializer: D,
    ) -> Result<Option<Decimal>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt = Option::<Decimal>::deserialize(deserializer)?;
        if let Some(d) = opt {
            return Ok(Some(d.round_dp(4)));
        }
        Ok(None)
    }
}

/// User transaction record. This is stored as history.
pub enum UserTxRecord {
    /// Deposit record.
    /// A deposit has different statuses: normal, disputed, or chargedback.
    ///   dispute -> deposit will move to disputed status, amount is in held
    ///   resolve -> deposit will move to normal status, amount is in available
    ///   chargeback -> deposit will move to chargedback status, amount will be returned to external account
    Deposit {
        client_id: ClientId,
        amount: Decimal,
        status: DepositStatus,
    },
    /// Withdrawal record
    /// No meaningful data is stored here since it's not used. In the assignment, it's not necessary to store
    /// withdrawal at all. The reason to add it here is to maintain consistency with deposit and also make it
    /// easier to get the transaction id.
    Withdrawal,
}

/// Status of a deposit.
#[derive(Eq, PartialEq, Debug)]
pub enum DepositStatus {
    Normal,
    Disputed,
    Chargeback,
}

/// Client data stored in the application.
#[derive(Debug)]
pub struct ClientData {
    pub id: ClientId,
    pub available: Decimal,
    pub held: Decimal,
    pub is_locked: bool,
}

impl ClientData {
    pub fn new(id: ClientId) -> ClientData {
        ClientData {
            id,
            available: Decimal::zero(),
            held: Decimal::zero(),
            is_locked: false,
        }
    }

    pub fn total(&self) -> Decimal {
        self.available.saturating_add(self.held)
    }
}

impl Serialize for ClientData {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("ClientData", 4)?;
        state.serialize_field("client", &self.id)?;
        state.serialize_field("available", &self.available)?;
        state.serialize_field("held", &self.held)?;
        state.serialize_field("total", &self.total())?;
        state.serialize_field("locked", &self.is_locked)?;
        state.end()
    }
}
