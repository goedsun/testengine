use crate::models::{ClientData, ClientId, DepositStatus, TransactionRecord, TxId, UserTxRecord};
use anyhow::{anyhow, bail, Error, Result};
use log::{debug, error};
use rust_decimal::Decimal;
use std::{collections::HashMap, io};

fn error_client_not_exist(id: ClientId) -> Error {
    anyhow!("client {id} does not exist")
}

fn error_tx_not_exist(id: TxId) -> Error {
    anyhow!("transaction {id} does not exist")
}

fn forbidden_when_locked(client_data: &ClientData) -> Result<()> {
    if client_data.is_locked {
        bail!(
            " operation is not allowed for locked account, `client_id` is {}",
            client_data.id
        );
    }

    Ok(())
}

/// Engine stores client data and transaction records separately.
/// The structure is not memory efficient enough. I don't have enough
/// time to implement it, check readme file for more detail for my 
/// idea for improvement.
pub struct Engine {
    client_data: HashMap<ClientId, ClientData>,
    tx_records: HashMap<TxId, UserTxRecord>,
}

impl Engine {
    /// Create a new engine instance.
    pub fn new() -> Engine {
        Engine {
            client_data: HashMap::new(),
            tx_records: HashMap::new(),
        }
    }

    /// Process a transaction record and return the result.
    pub fn process(&mut self, tx: TransactionRecord) -> Result<()> {
        match tx {
            TransactionRecord::Deposit { tx, client, amount } => self.deposit(tx, client, amount),
            TransactionRecord::Withdrawal { tx, client, amount } => {
                self.withdrawal(tx, client, amount)
            }
            TransactionRecord::Dispute { tx, client } => self.dispute(tx, client),
            TransactionRecord::Resolve { tx, client } => self.resolve(tx, client),
            TransactionRecord::Chargeback { tx, client } => self.chargeback(tx, client),
        }
    }

    pub fn write_output(&self) -> Result<()> {
        let mut csv_writer = csv::Writer::from_writer(io::stdout());

        for (_, v) in self.client_data.iter() {
            csv_writer.serialize(v)?;
        }

        csv_writer.flush()?;

        Ok(())
    }

    fn ensure_unique_tx_id(&self, id: TxId) -> Result<()> {
        if self.tx_records.contains_key(&id) {
            bail!("invalid request: duplicate transaction id");
        }
        Ok(())
    }

    fn get_and_validate_deposit_for_dispute_related_op(
        &mut self,
        incoming_client_id: &ClientId,
        tx_id: TxId,
        expected_status: DepositStatus,
    ) -> Result<(Decimal, &mut DepositStatus, &mut ClientData)> {
        let UserTxRecord::Deposit {
            client_id,
            amount,
            status,
        } = self
            .tx_records
            .get_mut(&tx_id)
            .ok_or(error_tx_not_exist(tx_id))?
        else {
            bail!("transaction {tx_id} is withdrawal, operation not allowed");
        };

        if *status != expected_status {
            bail!("invalid deposit status, current status is {:?}", status);
        }

        if client_id != incoming_client_id {
            bail!(
                "invalid request: client {incoming_client_id} is not owner of transaction {tx_id}"
            );
        }

        let client_data = self
            .client_data
            .get_mut(client_id)
            .ok_or(error_client_not_exist(*client_id))?;

        Ok((*amount, status, client_data))
    }

    // the incoming transaction id should not exist
    fn deposit(&mut self, tx_id: TxId, client_id: ClientId, amount: Decimal) -> Result<()> {
        self.ensure_unique_tx_id(tx_id)?;

        let client_data = self.client_data.entry(client_id).or_insert_with(|| {
            debug!("client with `client_id` {client_id} does not exist, created now");
            ClientData::new(client_id)
        });

        // todo: test
        forbidden_when_locked(client_data)?;

        let record = UserTxRecord::Deposit {
            client_id,
            amount,
            status: DepositStatus::Normal,
        };

        self.tx_records.insert(tx_id, record);
        // assumption: here I assume the number won't be super large, it won't happen in practice!
        client_data.available = client_data.available.saturating_add(amount);

        Ok(())
    }

    fn withdrawal(&mut self, tx_id: TxId, client_id: ClientId, amount: Decimal) -> Result<()> {
        self.ensure_unique_tx_id(tx_id)?;

        let client_data = self
            .client_data
            .get_mut(&client_id)
            .ok_or(error_client_not_exist(client_id))?;

        forbidden_when_locked(client_data)?;

        if client_data.available < amount {
            bail!("insufficient balance");
        }

        // below operation should result in a non-negative number due to the above check
        client_data.available = client_data.available.saturating_sub(amount);
        self.tx_records.insert(tx_id, UserTxRecord::Withdrawal);

        Ok(())
    }

    // after account is locked, dispute can still happen
    fn dispute(&mut self, tx_id: TxId, client_id: ClientId) -> Result<()> {
        let (amount, status, client_data) = self.get_and_validate_deposit_for_dispute_related_op(
            &client_id,
            tx_id,
            DepositStatus::Normal,
        )?;

        *status = DepositStatus::Disputed;

        client_data.available = client_data.available.saturating_sub(amount);
        client_data.held = client_data.held.saturating_add(amount);

        Ok(())
    }

    // after account is locked, resolve can still happen
    fn resolve(&mut self, tx_id: TxId, client_id: ClientId) -> Result<()> {
        let (amount, status, client_data) = self.get_and_validate_deposit_for_dispute_related_op(
            &client_id,
            tx_id,
            DepositStatus::Disputed,
        )?;

        if client_data.held < amount {
            // should never happen in theory
            // I think if this happens, manual intervention is required
            error!("held is smaller than required amount for {client_id}");
            bail!("critical error: held does not have enough amount")
        }

        *status = DepositStatus::Normal;
        client_data.available = client_data.available.saturating_add(amount);
        client_data.held = client_data.held.saturating_sub(amount);

        Ok(())
    }

    // after account is locked, chargeback can still happen
    fn chargeback(&mut self, tx_id: TxId, client_id: ClientId) -> Result<()> {
        let (amount, status, client_data) = self.get_and_validate_deposit_for_dispute_related_op(
            &client_id,
            tx_id,
            DepositStatus::Disputed,
        )?;

        if client_data.held < amount {
            // should never happen in theory
            // I think if this happens, manual intervention is required
            error!("held is smaller than required amount for {client_id}");
            bail!("critical error: held does not have enough amount")
        }

        *status = DepositStatus::Chargeback;
        client_data.held = client_data.held.saturating_sub(amount);
        client_data.is_locked = true;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn test_deposit_and_withdrawal() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id1 = 1;
        let tx_id2 = 2;

        // Test deposit
        let deposit_amount = dec!(100.0);
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id1,
                client: client_id,
                amount: deposit_amount,
            })
            .unwrap();
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert_eq!(client_data.available, deposit_amount);
        assert_eq!(client_data.total(), deposit_amount);

        // Test withdrawal
        let withdrawal_amount = dec!(50.0);
        engine
            .process(TransactionRecord::Withdrawal {
                tx: tx_id2,
                client: client_id,
                amount: withdrawal_amount,
            })
            .unwrap();
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert_eq!(client_data.available, deposit_amount - withdrawal_amount);
        assert_eq!(client_data.total(), deposit_amount - withdrawal_amount);
    }

    #[test]
    fn test_dispute_and_resolve() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id1 = 1;

        // Deposit first
        let deposit_amount = dec!(100.0);
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id1,
                client: client_id,
                amount: deposit_amount,
            })
            .unwrap();

        // Test dispute
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id1,
                client: client_id,
            })
            .unwrap();
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert_eq!(client_data.available, dec!(0));
        assert_eq!(client_data.held, deposit_amount);
        assert_eq!(client_data.total(), deposit_amount);

        // Test resolve
        engine
            .process(TransactionRecord::Resolve {
                tx: tx_id1,
                client: client_id,
            })
            .unwrap();
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert_eq!(client_data.available, deposit_amount);
        assert_eq!(client_data.held, dec!(0));
        assert_eq!(client_data.total(), deposit_amount);
    }

    #[test]
    fn test_chargeback() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id1 = 1;

        // Deposit first
        let deposit_amount = dec!(100.0);
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id1,
                client: client_id,
                amount: deposit_amount,
            })
            .unwrap();

        // Dispute
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id1,
                client: client_id,
            })
            .unwrap();

        // Test chargeback
        engine
            .process(TransactionRecord::Chargeback {
                tx: tx_id1,
                client: client_id,
            })
            .unwrap();
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert_eq!(client_data.available, dec!(0));
        assert_eq!(client_data.held, dec!(0));
        assert_eq!(client_data.total(), dec!(0));
        assert!(client_data.is_locked);
    }

    #[test]
    fn test_insufficient_funds_withdrawal() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id1 = 1;

        let deposit_amount = dec!(100.0);
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id1,
                client: client_id,
                amount: deposit_amount,
            })
            .unwrap();

        let withdrawal_amount = dec!(200.0);
        let result = engine.process(TransactionRecord::Withdrawal {
            tx: 2,
            client: client_id,
            amount: withdrawal_amount,
        });
        assert_eq!(result.unwrap_err().to_string(), "insufficient balance");
    }

    #[test]
    fn test_dispute_non_existent_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        let result = engine.process(TransactionRecord::Dispute {
            tx: tx_id,
            client: client_id,
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            format!("transaction {tx_id} does not exist")
        );
    }

    #[test]
    fn test_resolve_non_existent_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        let result = engine.process(TransactionRecord::Resolve {
            tx: tx_id,
            client: client_id,
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            format!("transaction {tx_id} does not exist")
        );
    }

    #[test]
    fn test_chargeback_non_existent_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        let result = engine.process(TransactionRecord::Chargeback {
            tx: tx_id,
            client: client_id,
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            format!("transaction {tx_id} does not exist")
        );
    }

    #[test]
    fn test_locked_account_operation() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id1 = 1;

        // Deposit and chargeback to lock the account
        let deposit_amount = dec!(100.0);
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id1,
                client: client_id,
                amount: deposit_amount,
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id1,
                client: client_id,
            })
            .unwrap();
        engine
            .process(TransactionRecord::Chargeback {
                tx: tx_id1,
                client: client_id,
            })
            .unwrap();

        // Try to deposit again
        let result = engine.process(TransactionRecord::Deposit {
            tx: 2,
            client: client_id,
            amount: dec!(50.0),
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            " operation is not allowed for locked account, `client_id` is 1"
        );

        // Try to withdraw from the locked account
        let result = engine.process(TransactionRecord::Withdrawal {
            tx: 3,
            client: client_id,
            amount: dec!(10.0),
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            " operation is not allowed for locked account, `client_id` is 1"
        );
    }

    #[test]
    fn test_multiple_deposits() {
        let mut engine = Engine::new();
        let client_id = 1;

        // First deposit
        engine
            .process(TransactionRecord::Deposit {
                tx: 1,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert_eq!(client_data.available, dec!(100.0));
        assert_eq!(client_data.total(), dec!(100.0));

        // Second deposit
        engine
            .process(TransactionRecord::Deposit {
                tx: 2,
                client: client_id,
                amount: dec!(50.0),
            })
            .unwrap();
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert_eq!(client_data.available, dec!(150.0));
        assert_eq!(client_data.total(), dec!(150.0));
    }

    #[test]
    fn test_dispute_withdrawal() {
        let mut engine = Engine::new();
        let client_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: 1,
                client: client_id,
                amount: dec!(200.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Withdrawal {
                tx: 2,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Dispute {
            tx: 2,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "transaction 2 is withdrawal, operation not allowed"
        );
    }

    #[test]
    fn test_dispute_already_disputed_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id,
                client: client_id,
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Dispute {
            tx: tx_id,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid deposit status, current status is Disputed"
        );
    }

    #[test]
    fn test_dispute_by_non_owner() {
        let mut engine = Engine::new();
        let client_id_1 = 1;
        let client_id_2 = 2;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id_1,
                amount: dec!(100.0),
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Dispute {
            tx: tx_id,
            client: client_id_2,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid request: client 2 is not owner of transaction 1"
        );
    }

    #[test]
    fn test_dispute_on_locked_account() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id_1 = 1;
        let tx_id_2 = 2;

        // Deposit two transactions
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id_1,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id_2,
                client: client_id,
                amount: dec!(50.0),
            })
            .unwrap();

        // Lock the account using the first transaction
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id_1,
                client: client_id,
            })
            .unwrap();
        engine
            .process(TransactionRecord::Chargeback {
                tx: tx_id_1,
                client: client_id,
            })
            .unwrap();

        // Dispute the second transaction on the now-locked account
        let result = engine.process(TransactionRecord::Dispute {
            tx: tx_id_2,
            client: client_id,
        });
        assert!(result.is_ok());

        // Verify the state
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert!(client_data.is_locked);
        assert_eq!(client_data.available, dec!(0));
        assert_eq!(client_data.held, dec!(50.0));
    }

    #[test]
    fn test_resolve_charged_back_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id,
                client: client_id,
            })
            .unwrap();
        engine
            .process(TransactionRecord::Chargeback {
                tx: tx_id,
                client: client_id,
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Resolve {
            tx: tx_id,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid deposit status, current status is Chargeback"
        );
    }

    #[test]
    fn test_resolve_withdrawal() {
        let mut engine = Engine::new();
        let client_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: 1,
                client: client_id,
                amount: dec!(200.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Withdrawal {
                tx: 2,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Resolve {
            tx: 2,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "transaction 2 is withdrawal, operation not allowed"
        );
    }

    #[test]
    fn test_resolve_by_non_owner() {
        let mut engine = Engine::new();
        let client_id_1 = 1;
        let client_id_2 = 2;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id_1,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id,
                client: client_id_1,
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Resolve {
            tx: tx_id,
            client: client_id_2,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid request: client 2 is not owner of transaction 1"
        );
    }

    #[test]
    fn test_resolve_non_disputed_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Resolve {
            tx: tx_id,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid deposit status, current status is Normal"
        );
    }

    #[test]
    fn test_resolve_on_locked_account() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id_1 = 1;
        let tx_id_2 = 2;

        // Deposit two transactions
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id_1,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id_2,
                client: client_id,
                amount: dec!(50.0),
            })
            .unwrap();

        // Dispute both transactions
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id_1,
                client: client_id,
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id_2,
                client: client_id,
            })
            .unwrap();

        // Lock the account using the first transaction
        engine
            .process(TransactionRecord::Chargeback {
                tx: tx_id_1,
                client: client_id,
            })
            .unwrap();

        // Resolve the second transaction on the now-locked account
        let result = engine.process(TransactionRecord::Resolve {
            tx: tx_id_2,
            client: client_id,
        });
        assert!(result.is_ok());

        // Verify the state
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert!(client_data.is_locked);
        assert_eq!(client_data.available, dec!(50.0));
        assert_eq!(client_data.held, dec!(0));
    }

    #[test]
    fn test_resolve_already_resolved_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id,
                client: client_id,
            })
            .unwrap();
        engine
            .process(TransactionRecord::Resolve {
                tx: tx_id,
                client: client_id,
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Resolve {
            tx: tx_id,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid deposit status, current status is Normal"
        );
    }

    #[test]
    fn test_chargeback_withdrawal() {
        let mut engine = Engine::new();
        let client_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: 1,
                client: client_id,
                amount: dec!(200.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Withdrawal {
                tx: 2,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Chargeback {
            tx: 2,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "transaction 2 is withdrawal, operation not allowed"
        );
    }

    #[test]
    fn test_chargeback_non_disputed_tx() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Chargeback {
            tx: tx_id,
            client: client_id,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid deposit status, current status is Normal"
        );
    }

    #[test]
    fn test_chargeback_by_non_owner() {
        let mut engine = Engine::new();
        let client_id_1 = 1;
        let client_id_2 = 2;
        let tx_id = 1;

        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id,
                client: client_id_1,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id,
                client: client_id_1,
            })
            .unwrap();

        let result = engine.process(TransactionRecord::Chargeback {
            tx: tx_id,
            client: client_id_2,
        });
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid request: client 2 is not owner of transaction 1"
        );
    }

    #[test]
    fn test_chargeback_on_locked_account() {
        let mut engine = Engine::new();
        let client_id = 1;
        let tx_id_1 = 1;
        let tx_id_2 = 2;

        // Deposit two transactions
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id_1,
                client: client_id,
                amount: dec!(100.0),
            })
            .unwrap();
        engine
            .process(TransactionRecord::Deposit {
                tx: tx_id_2,
                client: client_id,
                amount: dec!(50.0),
            })
            .unwrap();

        // Dispute both transactions
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id_1,
                client: client_id,
            })
            .unwrap();
        engine
            .process(TransactionRecord::Dispute {
                tx: tx_id_2,
                client: client_id,
            })
            .unwrap();

        // Lock the account using the first transaction
        engine
            .process(TransactionRecord::Chargeback {
                tx: tx_id_1,
                client: client_id,
            })
            .unwrap();

        // Chargeback the second transaction on the now-locked account
        let result = engine.process(TransactionRecord::Chargeback {
            tx: tx_id_2,
            client: client_id,
        });
        assert!(result.is_ok());

        // Verify the state
        let client_data = engine.client_data.get(&client_id).unwrap();
        assert!(client_data.is_locked);
        assert_eq!(client_data.available, dec!(0));
        assert_eq!(client_data.held, dec!(0));
    }
}
