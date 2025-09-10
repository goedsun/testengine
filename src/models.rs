use anyhow::{bail, Error, Result};
use rust_decimal::{prelude::Zero, Decimal};
use serde::de::Error as _;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use transaction_record_csv::{TransactionRecordFromCsv, TransactionType};

pub type ClientId = u16;
pub type TxId = u32;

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

pub enum UserTxRecord {
    Deposit {
        client_id: ClientId,
        amount: Decimal,
        status: DepositStatus,
    },
    Withdrawal,
}

#[derive(Eq, PartialEq, Debug)]
pub enum DepositStatus {
    Normal,
    Disputed,
    Chargeback,
}

#[derive(Debug)]
pub struct ClientData {
    pub id: ClientId,
    pub available: Decimal,
    // can be computed on the fly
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
        self.available.saturating_add(self.held).round_dp(4)
    }
}

impl Serialize for ClientData {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // 3 is the number of fields in the struct.
        let mut state = serializer.serialize_struct("ClientData", 3)?;
        state.serialize_field("client", &self.id)?;
        state.serialize_field("available", &self.available)?;
        state.serialize_field("held", &self.held)?;
        state.serialize_field("total", &self.total())?;
        state.serialize_field("locked", &self.is_locked)?;
        state.end()
    }
}
