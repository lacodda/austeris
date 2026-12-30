# Changelog

All notable changes to this project are documented in this file.

## [0.20.0] - 2026-12-30

### Bug Fixes
- Run the dashboard in a container per service
- Keep the amounts on a phone's screen
- Keep the first copy once there are books to copy
- Count what is new without a plural to get wrong

### Build
- Speak TLS through aws-lc-rs alone
- Take the rest of the latest
- Take the components of dowel-ui 1.5
- Take the docs site's newest packages

### CI
- Install the image the way the guide says, in both shapes

### Documentation
- Say that the books are copied and looked over

### Features
- Say that a line recorded a draft, and where to sort it
- Copy the whole installation into one file and put it back
- Look an installation over, and report it without whose it is
- Leave no screen of the demo household empty

### Testing
- Hold the site to its address and the guide to this version

## [0.19.0] - 2026-12-07

### Bug Fixes
- Space the account page and hold the chart's place while it loads

### Build
- Take dowel-ui 1.3 and the rest of the latest
- Keep the ring provider rustls 0.23.48 deprecates

### Documentation
- Document reconciliation, balances by day and gaps

### Features
- Reconcile an account with what its bank says
- Reconcile an account and see its balance by day
- Reconcile an account from a terminal

## [0.18.0] - 2026-11-30

### Bug Fixes
- Answer no portfolio without an async that waits on nothing
- Give the payday panel the width when nothing came since
- Forward a service's bare prefix without a slash after it
- Fit twelve months to a phone, and say what a dipped day left out

### Build
- Take dowel-ui 1.2, whose Button keeps a close's type
- Take url 2.5.9 and the rest of the latest

### Dependencies
- State the versions the lock already takes

### Documentation
- Say what a person is worth, and how the overview reads it
- Say what v0.18 adds

### Features
- Hand the ledger the day each coin closed at as its rate
- Money in one currency at each day's rate, months of it, accounts in order
- A service that adds up everything a person has, day by day
- Open on an overview of everything, in one currency
- Austeris summary writes a month of money as a note

## [0.17.0] - 2026-11-20

### Breaking Changes
- ErrorBody.code and ErrorBody.params are always present;
params is an object, empty when there are none.
- A typed line that names nothing it was for, or only a
counterparty with no usual category, records a draft instead of being
refused; line.no_category, line.no_usual_category and
line.unknown_counterparty are no longer answered.

### Bug Fixes
- Read a currency word that leaves a line saying nothing as the category
- Close the connection a failed migration ran on
- Give every form's cancel the type of a button
- Name the batch actions with verbs in Russian
- Keep the batch actions together on a phone

### Build
- Name the docs site as the crates' homepage
- Accept chrono being unmaintained until the move to jiff

### Dependencies
- Update the stack and take dowel-ui 1.0

### Documentation
- Describe drafts, batches, merging, the trade trash and error codes
- Show an error with its code, and say what v0.17 adds

### Features
- Answer every error with a code a client can translate
- Record drafts, change many entries at once, merge counterparties
- Bring a deleted trade back from the trash
- Sort entries in batches and by keyboard, and bring trades back

### Refactoring
- Read a rejection's reason by reference

## [0.16.0] - 2026-11-11

### Bug Fixes
- Find a category of two words typed as one
- Describe an exchange with i18next's own TFunction
- Hand i18next 27 the facts of an error as the record it always is
- Name the account's currency in a receive's help only once there is one

### Build
- Take dowel-ui 0.43 and its overlay scrollbars
- Let furca's release engine drive a release
- Take dowel-ui 0.43's copies of its primitives

### CI
- Install protoc for the shopfronts check, which builds the binary
- Install Tesseract from another mirror when Ubuntu's do not answer

### Dependencies
- Take the latest crates and packages

### Documentation
- Quote the paths in the import examples
- Say the portfolio counts lots, gains and fees

### Features
- Let a module file money under a category of its own
- Count lots, what they cost and what each sale gained
- Bring a coin the tracker bought for nothing as units received
- Receive a staking reward, so a sale has a gain to see
- Show what sales gained, the lots held, and units received

## [0.15.0] - 2026-10-31

### Bug Fixes
- Pay the household enough to end a month above nothing
- Record each planned trade once, whatever day the demo runs

### Build
- Take minimatch 11 under eslint, for GHSA-g3hv-75wg-m249

### Documentation
- Moving from the 2025 tracker, and the keys and prices it uses

### Features
- Name a trade or a snapshot by an idempotency key
- Record a history of prices brought from elsewhere
- Bring the 2025 tracker's records into the books

## [0.14.0] - 2026-10-26

### Bug Fixes
- Drop what dowel 0.40 fixed, and let the period filter be cleared

### CI
- Take the latest Node 22 in every job

### Dependencies
- Update the dependencies, and take dowel 0.40's components

### Documentation
- The portfolio, the money a trade moves, and entries a module keeps

### Features
- Money into holdings and entries a module keeps
- Price an instrument by hand and say what instruments are
- Trades, positions, their value and snapshots
- Invest from a broker and a coin exchange
- Value a coin in any currency the ledger has a rate for
- A portfolio screen, and a trade's money shown as the trade's

## [0.13.0] - 2026-10-20

### Bug Fixes
- Take the patched root certificates and zip
- Move files out of folders the owner made, and leave a stuck one alone
- Post only the demo's own holds on a restart

### Build
- Install what fell behind the lockfile before a script runs

### Documentation
- Receipts, the folder they arrive in and exchange slips
- Say the status in three lines

### Features
- Find a shop by its tax number and post an entry with its file
- Find the person an address belongs to
- Read receipts into the books and exchange slips from a photo

## [0.12.0] - 2026-10-15

### Bug Fixes
- Stack trash rows on a phone and say a posting in lower case

### CI
- Audit the crates, the web interface and the documentation site

### Dependencies
- Update the toolchain and dependencies

### Documentation
- An entry's history, its files and the trash

### Features
- Say on whose behalf a transaction writes
- Keep each entry's history, its files and a trash
- Show an entry's files and history, and the trash

## [0.11.0] - 2026-10-12

### Bug Fixes
- Record on this machine's day, not the server's
- Give every button an entry on a stand seeded a day at a time

### Documentation
- Recording from a phone, templates and a second press

### Features
- Carry a code and its params in error bodies
- Templates, entries again, previews and a second-press guard
- Answer a second press with --again, and seed demo buttons
- Code every refusal of a typed line
- Record from a phone

## [0.10.0] - 2026-10-08

### Bug Fixes
- Name the notifications region in the interface's language

### CI
- Build and check the web interface

### Documentation
- The web interface

### Features
- Accounts, entries, exchanges and held payments in the browser
- Serve the web interface compiled into the binary

## [0.9.0] - 2026-10-02

### Breaking Changes
- A balance's `amount` counts only what the bank has posted; `available` is new. In a typed line `@word` names a counterparty, and the category is the first word that is not a mark.

### Dependencies
- Update the toolchain and dependencies

### Documentation
- Counterparties, places, tags, held payments and totals

### Features
- Name who, where and which tags, and hold payments
- Place an entry, and list and post held payments
- Give the household its shops, trip tags and held payments

## [0.8.0] - 2026-09-25

### Bug Fixes
- Speak TLS to price sources and remote installations
- Migrate an installation that already has entries

### Dependencies
- Update the toolchain and dependencies

### Features
- Exchange money between currencies, with the fee on a line of its own
- Read the day's rates from the central banks of Paraguay and Russia


## [0.7.0] - 2026-09-23

### Build
- Derive the dependency layer with cargo-chef

### CI
- Publish amd64 and arm64 images and smoke-test each

### Documentation
- Make the readme a shopfront

### Features
- Run every service in one process
- Seed a made-up household with austeris demo
- Install from the published image as one container
- Update, back up and restore a stand over ssh

### Testing
- Read the configuration table where it now lives


## [0.6.0] - 2026-09-17

### Bug Fixes
- Draw each icon size at the level that reads at it

### Documentation
- Write down why an entry has sides

### Features
- Read the caller the gateway vouched for
- Add the ledger's contract with the modules
- Open the books
- Serve the ledger, and record an entry from a terminal

## [0.5.0] - 2026-09-01

### Breaking Changes
- The gRPC services are now `identity.v1.IdentityService`
and `market.v1.MarketService`. Generated clients follow the new names.

### CI
- Hold the proto gate to breaking changes again

### Features
- Merge the services' OpenAPI into one document

### Refactoring
- Name the services as the linter demands

## [0.4.0] - 2026-09-01

### Breaking Changes
- `/api/v1/*` other than `/api/v1/auth/*` now answers 401
without a session cookie. Nothing consumed those paths yet.

### Bug Fixes
- Require a session for everything but signing in

### Features
- Add instruments and their prices

## [0.3.0] - 2026-09-01

### Documentation
- Add the documentation site

### Features
- Add people, passwords and sessions
- Forward to services and vouch for the caller

## [0.2.0] - 2026-09-01

### Build
- Package the workspace as one image and a compose stack

### Features
- Add reversible migrations scoped to one service's schema

## [0.1.0] - 2026-09-01

### Bug Fixes
- Update CmcResponse and CmcListing structures for listings/latest
- Improve validation error messages for detailed output
- Handle non-existent wallet_id and asset_id in POST /transactions with 400 error

### CI
- Replace the 2025 workflow with the release gate

### Documentation
- Enhance Swagger documentation for get_transactions and create_transaction
- Enhance Swagger documentation for assets and wallets
- Add comments for better code readability
- Update README and env example
- Add license, ADRs and release tooling for the rebuild
- Rewrite the README for the rebuild
- Regenerate the changelog for v0.1.0

### Features
- Added basic routes and models
- Add assets fetching from CoinMarketCap
- Add filtering and pagination to get_transactions
- Add portfolio value calculation endpoint with CMC quotes
- Add portfolio snapshot model and database table
- Add endpoint to create portfolio snapshot
- Add endpoint to list snapshots and compare with current portfolio
- Add error logging with log and env_logger
- Add DTO validation with validator crate
- Improve error handling with custom error type and JSON response
- Enhance success responses for POST /assets/update and POST /transactions
- Add asset_prices table and update assets with rank and cmc_id as INT
- Update CmcService to fetch prices for existing assets only
- Add AssetPriceRepository to store asset prices
- Add GET /assets/prices endpoint to retrieve latest asset prices
- Add asset_id filter to GET /assets/prices endpoint
- Add historical price retrieval endpoint
- Integrate Redis for caching latest asset prices
- Update PortfolioService to use Redis for portfolio value
- Add periodic price updates using tokio::time
- Add AssetService for asset management
- Add WalletService for wallet management
- Add TransactionService for transaction management
- Add SnapshotService for snapshot management
- Add datetime formatting utility
- Centralize database access in repositories
- Add Docker support for ARM (Raspberry Pi) and x86 (Windows) with configurable .env
- Initialize microservices project structure
- Implement austeris-common library
- Add REST routes, gRPC price endpoint and schema-scoped migrations
- Add the workspace, shared plumbing and the gateway

### Refactoring
- Replace all error types with anyhow
- Introduce repository module for database operations
- Introduce DTO module for API data transfer
- Extract portfolio logic into PortfolioService
- Update data model and add ORDER BY id ASC for assets query
- Add validation for FilterParams in get_transactions
- Simplify routes by delegating to services
- Add From traits for model-to-DTO mapping
- Unify SQL queries with QueryBuilder

