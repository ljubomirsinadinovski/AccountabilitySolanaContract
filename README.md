# Accountability Solana Program

Accountability lets a wallet stake SOL on an encrypted checklist. The program allows one active checklist per wallet. The staking wallet can complete it and recover the stake and account rent through the deadline plus a 10-minute transaction settlement period. The owner can forfeit early, and anyone can claim an expired stake after the settlement period. Forfeits and expired stakes go to the destination stored in the program's configuration account.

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
