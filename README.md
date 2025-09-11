# testengine
This is a toy project to simulate a financial engine. It reads transactions from a CSV file and processes them. Then the application outputs the account balances and status.

# Usage
```
cargo run -- <input_file>.csv > accounts.csv
```

# Assumptions in the implementation
- Transaction from the file happens chronologically.
- Same transaction id may exist. This assumption is made just to make the code robust. It introduces some extra memory usage in the code. Check ["Reduce the memory usage"](#Reduce-the-memory-usage) for more details.
- If account is locked:
  - deposit and withdrawal are not allowed.
  - Dispute, resolve and chargeback are allowed. We do this to keep the right status of the account. Also, dispute from and refund to the bank may happen since part of the amount may belong to other people.
- Extream amount should not happen. I am not doing extream amount validation for the appliaction, but in production, we should do it for safety and robustness.

# AI Usage
Gemini is used to create test plans (failed to save them to markdown file, since the quota is used up before doing that.) and generating unit tests.

# Methods to ensure correctness
- Reviewed test plan and tests covers different use cases and possible failures
- Manual testing. Files in `test_files` are used for testing during development. I assume the csv file always comes with right header and the deserializer is depending on that.
  - `testdata.csv` contains records with mix of valid and invalid data which convers the different cases can happen.
  - `empty.csv` contains no records.

# Notes
Output are not sorted by `client_id`, i think it's ok since in real work, the id is usually random Uuid. Sorting requires performance trade off. 

The code avoids `unwarp()` and if really necessary, it uses `expect()` or `unreachable!()`when it's 100% safe.
Two type of errors exist:
- Input validation error
- Application error created by `anyhow::bail!()`. (check below Improvements for error handling)
The errors are printed out using log. However, logs are disabled, in order to avoid any possibi of polluting the output. (should not, but just to be safe.)

# Improvements
## Reduce the memory usage
Currently, the engine stores all transactions and user account data.

The withdraw transaction is stored without data since it's not used anywhere in the application. I keep them for 2 reasons:
- To keep the history of transactions. This also helps logging the transaction id for tx uniqueness checking.
- It's more consistent and logical that a record contains both withdrawal and deposit.

There are still room for improvements in the code regarding memory usage.
- Replace Decimal(16 bytes) with floating number, it will reduce quite some memory usage.
- Only store necessary data. Below are some examples, however, at the cost of lost history.
  - Don't store withdraw.
  - Remove unused deposit. A deposit can be removed if it is chargeback.
  - If checking transaction id uniqueness is important, create a Hashset in the engine which stores transaction ids.
- More complex solution to reduce memory usage. We can use a cache to store recent transactions. Old transactions can be buffered in to storage. In this case, maybe a FIFO queue makes more sense. Since the older the transaction is, the less likely it is to get disputed. This solution costs look-up performance.

## Performance considerations
The code is not async, that means it will keep using the CPU resources. This cannot be used in production.

## Error Handling and logging
Current applciation just use anyhow to handle runtime errors, regardless if it's request error or appliaction error. All the errors are passed to the main function, and get printed in the message `failed to process transaction {row_str} with error: \"{e}\""`. However, better error handling can be achieved by defining detailed error types, and based on the error type, user can decide how to handle the errors. For example, if the error is a request error, the user can just log it and ignore it. If the error is critical error, there may be a bug in the code or something extreamly wrong happens which requires manual checking.
