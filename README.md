# Accountability Web3 Solana Program

The escrow program behind [Accountability Web3](https://todo.sinadino.com), a commitment contract for your TODO list on Solana: stake SOL on a checklist with a deadline from 1 hour to 7 days, sign complete in time and the program refunds you. The app runs at [todo.sinadino.com](https://todo.sinadino.com); this repository holds only the on-chain program.

Accountability Web3 lets a wallet stake SOL on an encrypted checklist. The program allows one active checklist per wallet. The staking wallet can complete it and recover the stake and account rent through the deadline plus a 10-minute transaction settlement period. The owner can forfeit early, and anyone can claim an expired stake after the settlement period. Forfeits and expired stakes go to the destination stored in the program's configuration account.

## Build

With Rust and the Agave Solana tools installed, run this from the repository root. The project uses Agave v4.1.1 in CI and pins its Rust dependencies in `Cargo.lock`.

```sh
cargo build-sbf -- --locked
```

The compiled program is written to `target/deploy/accountability.so`. A default build is the devnet program. To build the mainnet program, add the `mainnet` feature:

```sh
cargo build-sbf --features mainnet -- --locked
```

The source holds both networks' program address and config admin. An all-ones address (`11111111111111111111111111111111`) means the program is not deployed on that network yet.

## Mainnet

The mainnet program is `8qwhpwPP6v7hZfZRNPsH53ehxytvEnNYGKxqGhVrX3rK`. Its upgrade authority is burned, so the deployed code can never change.

To check that it is this source, build it reproducibly with [solana-verify](https://github.com/Ellipsis-Labs/solana-verifiable-build) 0.5.2 (Docker required) and compare the hashes:

```sh
solana-verify build --library-name accountability -- --features mainnet
solana-verify get-executable-hash target/deploy/accountability.so
solana-verify get-program-hash -u https://api.mainnet-beta.solana.com 8qwhpwPP6v7hZfZRNPsH53ehxytvEnNYGKxqGhVrX3rK
```

Both hashes are `432377c729ff5d7d8f0012fa01e3e0745f8989cb055e4cc20de6c416542e4fc2`.
