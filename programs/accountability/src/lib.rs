//! todo.sinadino.com -> SOL-staked TODO escrow on Solana to keep you accountable.
//!
//! This is the on-chain escrow program for the Accountability application
//! currently published under the `todo.sinadino.com` product domain. The domain
//! is informational branding only: it is not used in account derivation,
//! authorization, settlement, or any other program logic.
//!
//! One active commitment (a staked, encrypted TODO checklist) per wallet, enforced
//! structurally by the escrow PDA seeds `["commitment", wallet]`. The program
//! never sees plaintext: task text arrives as client-side-encrypted ciphertext.
//!
//! Money paths (invariants, each covered by a test):
//! - `create`  : validates a 1 hour to 168 hour window, amount ≥ the escrow account's
//!               current rent, read from the Rent sysvar (no upper cap,
//!               each staker chooses how much of their own SOL to put at risk).
//! - `complete`: only the staking wallet, accepted until deadline + 600s grace;
//!               refunds stake + rent by closing the account to the owner.
//! - `forfeit` : only the staking wallet, any time; voluntarily gives up the
//!               stake early (funds → config forfeit destination) to free the
//!               active commitment slot. The admin can never trigger it.
//! - `complete` and `forfeit` name the checklist they are for by its
//!               `created_at`, and fail if the slot now holds another one, so a
//!               transaction signed for one checklist can never settle the next.
//! - `claim`   : permissionless, only after deadline + 600s; stake + rent go to
//!               the forfeit destination stored in the admin-gated config PDA
//!               (never a caller-supplied address).

use anchor_lang::prelude::*;

// The program's address on each network. Both stay in the source, so the
// published code always matches both deployed programs: a default build is
// the devnet program, `cargo build-sbf --features mainnet` the mainnet one.
// The all-ones address means "not deployed there yet"; the deploy script
// fills it in once, the first time it deploys to that network.
#[cfg(not(feature = "mainnet"))]
declare_id!("12tngP6WZ9mxFnFe2aH3bPMPvwipbyZJnP4G8JCiRV5b");
#[cfg(feature = "mainnet")]
declare_id!("8qwhpwPP6v7hZfZRNPsH53ehxytvEnNYGKxqGhVrX3rK");

/// Deadlines are relative durations capped at one week.
pub const MAX_DURATION_SECONDS: i64 = 168 * 60 * 60;
/// Floor on the commitment window: 1 hour (3600s). The window is relative,
/// added to the chain's own clock inside `create()`, so no device clock is
/// involved; the app offers the same floor. Anything shorter isn't a
/// meaningful commitment.
pub const MIN_DURATION_SECONDS: i64 = 60 * 60;
/// Disclosed settlement allowance: complete() accepted until deadline + grace,
/// claim() only strictly after it, so the collector can never race the user.
pub const GRACE_SECONDS: i64 = 600;
/// Ciphertext allocation. Settle & re-stake sends claim() and create() in ONE
/// legacy Solana transaction (1232 bytes), together with the app's
/// compute-price instruction (44 bytes), which stops wallets from adding a fee
/// instruction of their own after the user approved the transaction. With
/// both beside it, 845 bytes of ciphertext is the most that fits.
pub const MAX_CIPHERTEXT_LEN: usize = 845;

pub const CONFIG_SEED: &[u8] = b"config";
pub const COMMITMENT_SEED: &[u8] = b"commitment";

/// Config-admin public key, one per network like the program address above.
/// The deployment script fills in a network's key the first time it deploys
/// there; tests build with a disposable admin instead.
#[cfg(not(feature = "mainnet"))]
pub const INITIAL_ADMIN_PUBKEY: Pubkey =
    pubkey!("8GSQEwCUUZhA5GZhWApLKgW7ZJyKxV7wsmHHgDfySHB1");
#[cfg(feature = "mainnet")]
pub const INITIAL_ADMIN_PUBKEY: Pubkey =
    pubkey!("GJJa4fHW8Vcc6xAfPhKSJ19BSok2EQta9PihN33zq4wt");

#[program]
pub mod accountability {
    use super::*;

    /// Initializes the global config with its fixed admin and initial forfeit
    /// destination, the `destination` account passed in.
    pub fn initialize_config(ctx: Context<InitializeConfig>) -> Result<()> {
        require_plain_wallet(&ctx.accounts.destination)?;
        let config = &mut ctx.accounts.config;
        config.admin = ctx.accounts.admin.key();
        config.forfeit_destination = ctx.accounts.destination.key();
        config.bump = ctx.bumps.config;
        Ok(())
    }

    /// Updates the forfeit destination to the `destination` account passed in.
    /// The config admin is immutable.
    pub fn update_forfeit_destination(ctx: Context<UpdateForfeitDestination>) -> Result<()> {
        require_plain_wallet(&ctx.accounts.destination)?;
        ctx.accounts.config.forfeit_destination = ctx.accounts.destination.key();
        Ok(())
    }

    /// Stakes SOL on an encrypted TODO checklist. PDA seeds allow only one active
    /// commitment per wallet; the slot becomes available when the account closes.
    pub fn create(
        ctx: Context<Create>,
        amount: u64,
        duration_seconds: i64,
        ciphertext: Vec<u8>,
    ) -> Result<()> {
        require!(
            duration_seconds >= MIN_DURATION_SECONDS,
            AccountabilityError::DurationTooShort
        );
        require!(
            duration_seconds <= MAX_DURATION_SECONDS,
            AccountabilityError::DurationTooLong
        );
        // The floor is the rent Solana charges today to store this escrow
        // account, read from the Rent sysvar and never hardcoded: the program
        // is frozen once its upgrade authority is burned, and Solana has
        // changed rent before. Rent itself is paid separately by `init`; this
        // only keeps a stake from being smaller than the deposit beside it.
        let min_stake = Rent::get()?.minimum_balance(8 + Commitment::INIT_SPACE);
        require!(amount >= min_stake, AccountabilityError::StakeBelowMinimum);
        require!(!ciphertext.is_empty(), AccountabilityError::CiphertextEmpty);
        require!(
            ciphertext.len() <= MAX_CIPHERTEXT_LEN,
            AccountabilityError::CiphertextTooLong
        );

        let now = Clock::get()?.unix_timestamp;
        let deadline = now
            .checked_add(duration_seconds)
            .ok_or(AccountabilityError::DurationInvalid)?;

        let commitment = &mut ctx.accounts.commitment;
        commitment.owner = ctx.accounts.owner.key();
        commitment.amount = amount;
        commitment.created_at = now;
        commitment.deadline = deadline;
        commitment.bump = ctx.bumps.commitment;
        commitment.cipher_len = ciphertext.len() as u16;
        commitment.ciphertext[..ciphertext.len()].copy_from_slice(&ciphertext);

        // Move the stake into the escrow PDA (rent was already paid via init).
        anchor_lang::system_program::transfer(
            CpiContext::new(
                ctx.accounts.system_program.key(),
                anchor_lang::system_program::Transfer {
                    from: ctx.accounts.owner.to_account_info(),
                    to: commitment.to_account_info(),
                },
            ),
            amount,
        )?;

        emit!(CommitmentCreated {
            wallet: ctx.accounts.owner.key(),
            amount,
            created_at: now,
            deadline,
        });
        Ok(())
    }

    /// Refund: only the staking wallet, accepted until deadline + grace.
    /// Closing the account returns stake + rent in one motion and frees the
    /// active commitment slot.
    ///
    /// The creation time and ciphertext hash name the checklist the owner
    /// was looking at when they signed, including same-second replacements.
    /// The PDA is reused across a wallet's checklists, so without it a
    /// transaction signed for one checklist, then held in the wallet while
    /// that checklist was replaced, would complete the replacement.
    pub fn complete(
        ctx: Context<Complete>,
        expected_created_at: i64,
        expected_ciphertext_hash: [u8; 32],
    ) -> Result<()> {
        let commitment = &ctx.accounts.commitment;
        commitment.require_same_checklist(expected_created_at, &expected_ciphertext_hash)?;
        let now = Clock::get()?.unix_timestamp;
        require!(
            now <= commitment.settlement_deadline()?,
            AccountabilityError::SettlementOver
        );

        emit!(CommitmentCompleted {
            wallet: commitment.owner,
            amount: commitment.amount,
            deadline: commitment.deadline,
            completed_at: now,
        });
        Ok(())
    }

    /// Permissionless settlement after the deadline and grace period. Funds
    /// are sent only to the destination stored in the config PDA.
    pub fn claim(ctx: Context<Claim>) -> Result<()> {
        let commitment = &ctx.accounts.commitment;
        let now = Clock::get()?.unix_timestamp;
        require!(
            now > commitment.settlement_deadline()?,
            AccountabilityError::SettlementNotOver
        );

        emit!(CommitmentForfeited {
            wallet: commitment.owner,
            amount: commitment.amount,
            deadline: commitment.deadline,
            claimed_at: now,
            destination: ctx.accounts.destination.key(),
        });
        Ok(())
    }

    /// Lets the staking wallet voluntarily forfeit at any time. The owner must
    /// sign, and funds are sent only to the destination stored in the config PDA.
    /// Like `complete`, it names the checklist it gives up by `created_at`, so
    /// the timestamp and ciphertext fingerprint must both match.
    pub fn forfeit(
        ctx: Context<Forfeit>,
        expected_created_at: i64,
        expected_ciphertext_hash: [u8; 32],
    ) -> Result<()> {
        let commitment = &ctx.accounts.commitment;
        commitment.require_same_checklist(expected_created_at, &expected_ciphertext_hash)?;
        let now = Clock::get()?.unix_timestamp;
        emit!(CommitmentForfeited {
            wallet: commitment.owner,
            amount: commitment.amount,
            deadline: commitment.deadline,
            claimed_at: now,
            destination: ctx.accounts.destination.key(),
        });
        Ok(())
    }
}

/// The forfeit destination must be a plain wallet: owned by the System
/// Program and holding no data. SOL sent to an account another program owns
/// (a token account, a mint, another contract's account) can only be moved by
/// that program, so a mistaken destination would trap every forfeit for good.
/// A multisig vault passes, and so does an address that never held SOL, which
/// the runtime presents as an empty System Program account.
fn require_plain_wallet(destination: &UncheckedAccount) -> Result<()> {
    require!(
        destination.key() != Pubkey::default()
            && destination.owner == &anchor_lang::system_program::ID
            && destination.data_is_empty(),
        AccountabilityError::InvalidForfeitDestination
    );
    Ok(())
}

#[derive(Accounts)]
pub struct InitializeConfig<'info> {
    #[account(
        init,
        payer = admin,
        space = 8 + Config::INIT_SPACE,
        seeds = [CONFIG_SEED],
        bump
    )]
    pub config: Account<'info, Config>,
    #[account(
        mut,
        address = INITIAL_ADMIN_PUBKEY @ AccountabilityError::AdminOnly
    )]
    pub admin: Signer<'info>,
    pub system_program: Program<'info, System>,
    /// CHECK: only read, and require_plain_wallet refuses anything but a plain
    /// System Program wallet with no data.
    pub destination: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct UpdateForfeitDestination<'info> {
    #[account(
        mut,
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = admin @ AccountabilityError::AdminOnly
    )]
    pub config: Account<'info, Config>,
    pub admin: Signer<'info>,
    /// CHECK: only read, and require_plain_wallet refuses anything but a plain
    /// System Program wallet with no data.
    pub destination: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct Create<'info> {
    // Creation depends only on fixed program constants; it does not read config.
    #[account(
        init,
        payer = owner,
        space = 8 + Commitment::INIT_SPACE,
        seeds = [COMMITMENT_SEED, owner.key().as_ref()],
        bump
    )]
    pub commitment: Box<Account<'info, Commitment>>,
    #[account(mut)]
    pub owner: Signer<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Complete<'info> {
    #[account(
        mut,
        seeds = [COMMITMENT_SEED, owner.key().as_ref()],
        bump = commitment.bump,
        has_one = owner @ AccountabilityError::OwnerOnly,
        close = owner
    )]
    pub commitment: Box<Account<'info, Commitment>>,
    #[account(mut)]
    pub owner: Signer<'info>,
}

#[derive(Accounts)]
pub struct Claim<'info> {
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    #[account(
        mut,
        seeds = [COMMITMENT_SEED, commitment.owner.as_ref()],
        bump = commitment.bump,
        close = destination
    )]
    pub commitment: Box<Account<'info, Commitment>>,
    /// CHECK: enforced to be the config-PDA forfeit destination; lamports-only
    /// recipient, no data is read or written.
    #[account(
        mut,
        constraint = destination.key() == config.forfeit_destination
            @ AccountabilityError::WrongForfeitDestination
    )]
    pub destination: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct Forfeit<'info> {
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    // The owner relationship and signature authorize voluntary forfeiture.
    #[account(
        mut,
        seeds = [COMMITMENT_SEED, owner.key().as_ref()],
        bump = commitment.bump,
        has_one = owner @ AccountabilityError::OwnerOnly,
        close = destination
    )]
    pub commitment: Box<Account<'info, Commitment>>,
    #[account(mut)]
    pub owner: Signer<'info>,
    /// CHECK: enforced to be the config-PDA forfeit destination; lamports-only
    /// recipient, no data is read or written.
    #[account(
        mut,
        constraint = destination.key() == config.forfeit_destination
            @ AccountabilityError::WrongForfeitDestination
    )]
    pub destination: UncheckedAccount<'info>,
}

#[account]
#[derive(InitSpace)]
pub struct Config {
    pub admin: Pubkey,
    pub forfeit_destination: Pubkey,
    pub bump: u8,
}

#[account]
#[derive(InitSpace)]
pub struct Commitment {
    pub owner: Pubkey,
    pub amount: u64,
    pub created_at: i64,
    pub deadline: i64,
    pub bump: u8,
    pub cipher_len: u16,
    pub ciphertext: [u8; MAX_CIPHERTEXT_LEN],
}

impl Commitment {
    /// The last second `complete()` is accepted: the deadline plus the
    /// settlement period. `claim()` opens one second later.
    fn settlement_deadline(&self) -> Result<i64> {
        Ok(self
            .deadline
            .checked_add(GRACE_SECONDS)
            .ok_or(AccountabilityError::DurationInvalid)?)
    }

    /// Refuses unless this is the checklist the owner signed for: the same
    /// creation time and the same encrypted content.
    fn require_same_checklist(&self, created_at: i64, ciphertext_hash: &[u8; 32]) -> Result<()> {
        let hash = solana_sha256_hasher::hash(&self.ciphertext[..self.cipher_len as usize]).to_bytes();
        require!(
            self.created_at == created_at && hash == *ciphertext_hash,
            AccountabilityError::WrongChecklist
        );
        Ok(())
    }
}

#[event]
pub struct CommitmentCreated {
    pub wallet: Pubkey,
    pub amount: u64,
    pub created_at: i64,
    pub deadline: i64,
}

#[event]
pub struct CommitmentCompleted {
    pub wallet: Pubkey,
    pub amount: u64,
    pub deadline: i64,
    pub completed_at: i64,
}

#[event]
pub struct CommitmentForfeited {
    pub wallet: Pubkey,
    pub amount: u64,
    pub deadline: i64,
    pub claimed_at: i64,
    pub destination: Pubkey,
}

#[error_code]
pub enum AccountabilityError {
    #[msg("Deadline calculation overflowed")]
    DurationInvalid,
    #[msg("Deadline must be at least 1 hour from now")]
    DurationTooShort,
    #[msg("Deadline exceeds the 168-hour (1 week) maximum")]
    DurationTooLong,
    #[msg("Stake is below the minimum. It must cover the account rent: a small deposit Solana requires to store your checklist on-chain, refunded to you when you complete (but forfeited along with your stake if you don't).")]
    StakeBelowMinimum,
    #[msg("Ciphertext must not be empty")]
    CiphertextEmpty,
    #[msg("Ciphertext exceeds the fixed allocation")]
    CiphertextTooLong,
    #[msg("Too late: the settlement period after the deadline has ended")]
    SettlementOver,
    #[msg("The settlement period after the deadline has not ended yet")]
    SettlementNotOver,
    #[msg("Only the staking wallet can complete or forfeit this commitment")]
    OwnerOnly,
    #[msg("Only the config admin can do this")]
    AdminOnly,
    #[msg("Forfeit destination does not match the config")]
    WrongForfeitDestination,
    // Appended last on purpose: Anchor numbers errors in declaration order,
    // so adding one anywhere else would renumber the ones before it.
    #[msg("This is not the checklist the transaction was signed for: it was replaced")]
    WrongChecklist,
    #[msg("Forfeit destination must be a plain wallet: owned by the System Program, with no data")]
    InvalidForfeitDestination,
}
