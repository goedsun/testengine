use crate::models::{ClientData, ClientId, DepositStatus, TransactionRecord, TxId, UserTxRecord};
use anyhow::{anyhow, bail, Error, Result};
use log::{debug, error};
use rust_decimal::Decimal;
use std::collections::HashMap;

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

pub struct Engine {
    client_data: HashMap<ClientId, ClientData>,
    deposit: HashMap<TxId, UserTxRecord>,
}

impl Engine {
    const OUTPUT_PATH: &'static str = "accounts.csv";

    pub fn new() -> Engine {
        Engine {
            client_data: HashMap::new(),
            deposit: HashMap::new(),
        }
    }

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
        let mut csv_writer = csv::Writer::from_path(Self::OUTPUT_PATH)?;

        for (_, v) in self.client_data.iter() {
            csv_writer.serialize(v)?;
        }

        csv_writer.flush()?;

        Ok(())
    }

    fn ensure_unique_tx_id(&self, id: TxId) -> Result<()> {
        if self.deposit.contains_key(&id) {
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
            .deposit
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

        self.deposit.insert(tx_id, record);
        // assumption: here I assume the number won't be super large, it won't happen in practice!
        client_data.available = client_data.available.saturating_add(amount);

        debug!("client {client_id} now has data {:?}", client_data);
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
        self.deposit.insert(tx_id, UserTxRecord::Withdrawal);

        debug!("client {client_id} now has data {:?}", client_data);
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

        debug!("client {client_id} now has data {:?}", client_data);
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
            error!("held is smaller than required amount for {client_id}");
            bail!("critical error: held does not have enough amount")
        }

        *status = DepositStatus::Normal;
        client_data.available = client_data.available.saturating_add(amount);
        client_data.held = client_data.held.saturating_sub(amount);

        debug!("client {client_id} now has data {:?}", client_data);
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
            error!("held is smaller than required amount for {client_id}");
            bail!("critical error: held does not have enough amount")
        }

        *status = DepositStatus::Chargeback;
        client_data.held = client_data.held.saturating_sub(amount);
        client_data.is_locked = true;

        Ok(())
    }
}
