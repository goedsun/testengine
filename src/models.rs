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

    pub fn deserialize_opt_decimal_with_round_dp_four<'de, D>(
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

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use serde::de::IntoDeserializer;

    // Tests for TryFrom<TransactionRecordFromCsv> for TransactionRecord
    #[test]
    fn test_transaction_record_from_csv_valid_deposit() {
        let record_csv = transaction_record_csv::TransactionRecordFromCsv {
            r#type: transaction_record_csv::TransactionType::Deposit,
            client: 1,
            tx: 1,
            amount: Some(dec!(100.0)),
        };
        let result: Result<TransactionRecord, _> = record_csv.try_into();
        assert!(result.is_ok());
        if let TransactionRecord::Deposit { tx, client, amount } = result.unwrap() {
            assert_eq!(tx, 1);
            assert_eq!(client, 1);
            assert_eq!(amount, dec!(100.0));
        } else {
            panic!("Expected Deposit");
        }
    }

    #[test]
    fn test_transaction_record_from_csv_valid_withdrawal() {
        let record_csv = transaction_record_csv::TransactionRecordFromCsv {
            r#type: transaction_record_csv::TransactionType::Withdrawal,
            client: 1,
            tx: 1,
            amount: Some(dec!(50.0)),
        };
        let result: Result<TransactionRecord, _> = record_csv.try_into();
        assert!(result.is_ok());
        if let TransactionRecord::Withdrawal { tx, client, amount } = result.unwrap() {
            assert_eq!(tx, 1);
            assert_eq!(client, 1);
            assert_eq!(amount, dec!(50.0));
        } else {
            panic!("Expected Withdrawal");
        }
    }

    #[test]
    fn test_transaction_record_from_csv_valid_dispute() {
        let record_csv = transaction_record_csv::TransactionRecordFromCsv {
            r#type: transaction_record_csv::TransactionType::Dispute,
            client: 1,
            tx: 1,
            amount: None,
        };
        let result: Result<TransactionRecord, _> = record_csv.try_into();
        assert!(result.is_ok());
        if let TransactionRecord::Dispute { tx, client } = result.unwrap() {
            assert_eq!(tx, 1);
            assert_eq!(client, 1);
        }
    }

    #[test]
    fn test_transaction_record_from_csv_missing_amount_deposit() {
        let record_csv = transaction_record_csv::TransactionRecordFromCsv {
            r#type: transaction_record_csv::TransactionType::Deposit,
            client: 1,
            tx: 1,
            amount: None,
        };
        let result: Result<TransactionRecord, _> = record_csv.try_into();
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "missing `amount` in transaction: 1"
        );
    }

    #[test]
    fn test_transaction_record_from_csv_zero_amount_deposit() {
        let record_csv = transaction_record_csv::TransactionRecordFromCsv {
            r#type: transaction_record_csv::TransactionType::Deposit,
            client: 1,
            tx: 1,
            amount: Some(dec!(0.0)),
        };
        let result: Result<TransactionRecord, _> = record_csv.try_into();
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid `amount` value 0.0 in transaction: 1"
        );
    }

    #[test]
    fn test_transaction_record_from_csv_negative_amount_deposit() {
        let record_csv = transaction_record_csv::TransactionRecordFromCsv {
            r#type: transaction_record_csv::TransactionType::Deposit,
            client: 1,
            tx: 1,
            amount: Some(dec!(-10.0)),
        };
        let result: Result<TransactionRecord, _> = record_csv.try_into();
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid `amount` value -10.0 in transaction: 1"
        );
    }

    #[test]
    fn test_transaction_record_from_csv_unexpected_amount_dispute() {
        let record_csv = transaction_record_csv::TransactionRecordFromCsv {
            r#type: transaction_record_csv::TransactionType::Dispute,
            client: 1,
            tx: 1,
            amount: Some(dec!(10.0)),
        };
        let result: Result<TransactionRecord, _> = record_csv.try_into();
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "unexpected `amount` in transaction: 1"
        );
    }

    // Tests for deserialize_opt_decimal_with_round_dp_four
    // These tests will fail unless `deserialize_opt_decimal_with_round_dp_four` is made public
    // and `serde_json` and `serde::de::IntoDeserializer` are in scope.
    // I'm including them as part of the test plan, but they won't pass without code changes.
    #[test]
    fn test_deserialize_opt_decimal_rounds_correctly() {
        let input = Some(dec!(123.456789));
        let deserialized = transaction_record_csv::deserialize_opt_decimal_with_round_dp_four(
            serde_json::value::to_value(input)
                .unwrap()
                .into_deserializer(),
        )
        .unwrap();
        assert_eq!(deserialized, Some(dec!(123.4568)));
    }

    #[test]
    fn test_deserialize_opt_decimal_no_rounding() {
        let input = Some(dec!(123.4567));
        let deserialized = transaction_record_csv::deserialize_opt_decimal_with_round_dp_four(
            serde_json::value::to_value(input)
                .unwrap()
                .into_deserializer(),
        )
        .unwrap();
        assert_eq!(deserialized, Some(dec!(123.4567)));
    }

    #[test]
    fn test_deserialize_opt_decimal_none() {
        let input: Option<Decimal> = None;
        let deserialized = transaction_record_csv::deserialize_opt_decimal_with_round_dp_four(
            serde_json::value::to_value(input)
                .unwrap()
                .into_deserializer(),
        )
        .unwrap();
        assert_eq!(deserialized, None);
    }

    // Tests for ClientData
    #[test]
    fn test_client_data_new() {
        let client_id = 1;
        let client_data = ClientData::new(client_id);
        assert_eq!(client_data.id, client_id);
        assert_eq!(client_data.available, dec!(0));
        assert_eq!(client_data.held, dec!(0));
        assert!(!client_data.is_locked);
    }

    #[test]
    fn test_client_data_total() {
        let mut client_data = ClientData::new(1);
        client_data.available = dec!(100.0);
        client_data.held = dec!(50.0);
        assert_eq!(client_data.total(), dec!(150.0));

        client_data.available = dec!(0.0);
        client_data.held = dec!(0.0);
        assert_eq!(client_data.total(), dec!(0.0));

        client_data.available = dec!(200.0);
        client_data.held = dec!(0.0);
        assert_eq!(client_data.total(), dec!(200.0));

        client_data.available = dec!(0.0);
        client_data.held = dec!(75.0);
        assert_eq!(client_data.total(), dec!(75.0));
    }

    // Tests for Serialize for ClientData
    // This test will fail unless `serde_json` is added to Cargo.toml and
    // `Decimal` serialization is configured to output numbers instead of strings.
    #[test]
    fn test_client_data_serialization() {
        let client_data = ClientData {
            id: 1,
            available: dec!(100.0),
            held: dec!(50.0),
            is_locked: false,
        };
        let serialized = serde_json::to_string(&client_data).unwrap();
        let expected =
            r#"{"client":1,"available":"100.0","held":"50.0","total":"150.0","locked":false}"#;
        assert_eq!(serialized, expected);

        let client_data_locked = ClientData {
            id: 2,
            available: dec!(0.0),
            held: dec!(0.0),
            is_locked: true,
        };
        let serialized_locked = serde_json::to_string(&client_data_locked).unwrap();
        let expected_locked =
            r#"{"client":2,"available":"0.0","held":"0.0","total":"0.0","locked":true}"#;
        assert_eq!(serialized_locked, expected_locked);
    }
}
