//! LiteSVM harness: deploys the program, creates mints, markets and funded
//! traders, and offers helpers to send transactions and read state.

#![allow(dead_code)]

use std::path::PathBuf;

use anchor_lang::solana_program::instruction::Instruction;
use anchor_lang::solana_program::program_pack::Pack;
use anchor_lang::solana_program::pubkey::Pubkey;
use anchor_lang::AccountDeserialize;
use anchor_spl::token_2022::spl_token_2022;
use ferrox_client::{
    self as client, InitializeMarketArgs, MarketKeys, OrderTypeArg, PlaceOrderArgs, SelfTradeArg,
    SideArg,
};
use ferrox_clob::state::{BookSide, EventQueueAccount, Market, OpenOrders};
use litesvm::types::{FailedTransactionMetadata, TransactionMetadata};
use litesvm::LiteSVM;
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;
use solana_transaction::Transaction;

pub const SPL_TOKEN: Pubkey = anchor_spl::token::ID;
pub const TOKEN_2022: Pubkey = anchor_spl::token_2022::ID;

pub const BASE_DECIMALS: u8 = 9;
pub const QUOTE_DECIMALS: u8 = 6;

/// Default market: 1 lot = 0.001 base (1e6 atoms); 1 tick = 1 quote atom
/// per lot, i.e. a price of `p` ticks = `p / 1000` quote per base.
pub const DEFAULT_ARGS: InitializeMarketArgs = InitializeMarketArgs {
    base_lot_size: 1_000_000,
    quote_tick_size: 1,
    taker_fee_bps: 20,
    maker_fee_bps: 5,
};

pub type TxResult = Result<TransactionMetadata, FailedTransactionMetadata>;

/// Path of the compiled program. Override with `FERROX_PROGRAM_SO`.
pub fn program_path() -> PathBuf {
    if let Ok(p) = std::env::var("FERROX_PROGRAM_SO") {
        return PathBuf::from(p);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/deploy/ferrox_clob.so")
}

/// A funded trader with token accounts for both mints.
pub struct Trader {
    pub kp: Keypair,
    pub base: Pubkey,
    pub quote: Pubkey,
}

impl Trader {
    pub fn key(&self) -> Pubkey {
        self.kp.pubkey()
    }
}

pub struct Env {
    pub svm: LiteSVM,
    pub payer: Keypair,
    pub authority: Keypair,
    pub mint_authority: Keypair,
    pub keys: MarketKeys,
    pub args: InitializeMarketArgs,
}

pub fn new_svm() -> LiteSVM {
    let mut svm = LiteSVM::new();
    svm.add_program_from_file(client::PROGRAM_ID, program_path())
        .unwrap_or_else(|e| {
            panic!(
                "load {}: {e:?}; run `anchor build` first",
                program_path().display()
            )
        });
    svm
}

pub fn send(
    svm: &mut LiteSVM,
    payer: &Keypair,
    ixs: &[Instruction],
    extra: &[&Keypair],
) -> TxResult {
    let mut signers: Vec<&Keypair> = vec![payer];
    for s in extra {
        if s.pubkey() != payer.pubkey() && !signers.iter().any(|x| x.pubkey() == s.pubkey()) {
            signers.push(s);
        }
    }
    let msg = Message::new(ixs, Some(&payer.pubkey()));
    // Sign only with keys the message requires, so negative tests can pass an
    // attacker keypair whose key is not (or no longer) a signer.
    let required = &msg.account_keys[..usize::from(msg.header.num_required_signatures)];
    signers.retain(|s| required.contains(&s.pubkey()));
    let tx = Transaction::new(&signers, msg, svm.latest_blockhash());
    let res = svm.send_transaction(tx);
    // Allow identical follow-up transactions.
    svm.expire_blockhash();
    res
}

/// Asserts failure with the given Anchor error name (from program logs).
#[track_caller]
pub fn assert_anchor_err(res: TxResult, name: &str) {
    match res {
        Ok(meta) => panic!(
            "expected {name}, got success; logs:\n{}",
            meta.logs.join("\n")
        ),
        Err(f) => {
            let needle = format!("Error Code: {name}.");
            assert!(
                f.meta.logs.iter().any(|l| l.contains(&needle)),
                "expected {name}; err {:?}; logs:\n{}",
                f.err,
                f.meta.logs.join("\n")
            );
        }
    }
}

/// Asserts the transaction failed (for runtime / token-program errors).
#[track_caller]
pub fn assert_fails_with(res: TxResult, log_fragment: &str) {
    match res {
        Ok(meta) => panic!(
            "expected failure, got success; logs:\n{}",
            meta.logs.join("\n")
        ),
        Err(f) => assert!(
            f.meta.logs.iter().any(|l| l.contains(log_fragment))
                || format!("{:?}", f.err).contains(log_fragment),
            "expected '{log_fragment}'; err {:?}; logs:\n{}",
            f.err,
            f.meta.logs.join("\n")
        ),
    }
}

#[track_caller]
pub fn ok(res: TxResult) -> TransactionMetadata {
    match res {
        Ok(m) => m,
        Err(f) => panic!("tx failed: {:?}\n{}", f.err, f.meta.logs.join("\n")),
    }
}

/// `system_program::create_account` (the system interface crate is not a
/// dependency, so the instruction is encoded by hand).
pub fn create_account(
    payer: &Pubkey,
    account: &Pubkey,
    lamports: u64,
    space: usize,
    owner: &Pubkey,
) -> Instruction {
    use anchor_lang::solana_program::instruction::AccountMeta;
    let mut data = Vec::with_capacity(52);
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    data.extend_from_slice(&(space as u64).to_le_bytes());
    data.extend_from_slice(owner.as_ref());
    Instruction {
        program_id: anchor_lang::system_program::ID,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*account, true),
        ],
        data,
    }
}

pub fn create_mint(
    svm: &mut LiteSVM,
    payer: &Keypair,
    authority: &Pubkey,
    decimals: u8,
    program: Pubkey,
) -> Pubkey {
    let mint = Keypair::new();
    let space = spl_token_2022::state::Mint::LEN;
    let lamports = svm.minimum_balance_for_rent_exemption(space);
    let ixs = [
        create_account(&payer.pubkey(), &mint.pubkey(), lamports, space, &program),
        spl_token_2022::instruction::initialize_mint2(
            &program,
            &mint.pubkey(),
            authority,
            None,
            decimals,
        )
        .unwrap(),
    ];
    ok(send(svm, payer, &ixs, &[&mint]));
    mint.pubkey()
}

pub fn create_token_account(
    svm: &mut LiteSVM,
    payer: &Keypair,
    mint: &Pubkey,
    owner: &Pubkey,
    program: Pubkey,
) -> Pubkey {
    let acct = Keypair::new();
    let space = spl_token_2022::state::Account::LEN;
    let lamports = svm.minimum_balance_for_rent_exemption(space);
    let ixs = [
        create_account(&payer.pubkey(), &acct.pubkey(), lamports, space, &program),
        spl_token_2022::instruction::initialize_account3(&program, &acct.pubkey(), mint, owner)
            .unwrap(),
    ];
    ok(send(svm, payer, &ixs, &[&acct]));
    acct.pubkey()
}

pub fn mint_to(
    svm: &mut LiteSVM,
    payer: &Keypair,
    mint: &Pubkey,
    dest: &Pubkey,
    authority: &Keypair,
    amount: u64,
    program: Pubkey,
) {
    let ix = spl_token_2022::instruction::mint_to(
        &program,
        mint,
        dest,
        &authority.pubkey(),
        &[],
        amount,
    )
    .unwrap();
    ok(send(svm, payer, &[ix], &[authority]));
}

pub fn token_balance(svm: &LiteSVM, account: &Pubkey) -> u64 {
    let acct = svm.get_account(account).expect("token account");
    spl_token_2022::state::Account::unpack_from_slice(
        &acct.data[..spl_token_2022::state::Account::LEN],
    )
    .unwrap()
    .amount
}

/// The three client-allocated accounts plus their create instructions.
pub fn book_accounts(svm: &LiteSVM, payer: &Pubkey) -> ([Keypair; 3], Vec<Instruction>) {
    let kps = [Keypair::new(), Keypair::new(), Keypair::new()];
    let sizes = [
        client::book_side_space(),
        client::book_side_space(),
        client::event_queue_space(),
    ];
    let ixs = kps
        .iter()
        .zip(sizes)
        .map(|(kp, size)| {
            client::create_program_account(
                payer,
                &kp.pubkey(),
                svm.minimum_balance_for_rent_exemption(size),
                size,
            )
        })
        .collect();
    (kps, ixs)
}

impl Env {
    /// A market over two fresh mints using the given token programs.
    pub fn with_programs(
        args: InitializeMarketArgs,
        base_program: Pubkey,
        quote_program: Pubkey,
    ) -> Self {
        let mut svm = new_svm();
        let payer = Keypair::new();
        let authority = Keypair::new();
        let mint_authority = Keypair::new();
        svm.airdrop(&payer.pubkey(), 1_000_000_000_000).unwrap();
        let base_mint = create_mint(
            &mut svm,
            &payer,
            &mint_authority.pubkey(),
            BASE_DECIMALS,
            base_program,
        );
        let quote_mint = create_mint(
            &mut svm,
            &payer,
            &mint_authority.pubkey(),
            QUOTE_DECIMALS,
            quote_program,
        );
        let (kps, mut ixs) = book_accounts(&svm, &payer.pubkey());
        let keys = MarketKeys::derive(
            authority.pubkey(),
            base_mint,
            quote_mint,
            base_program,
            quote_program,
            kps[0].pubkey(),
            kps[1].pubkey(),
            kps[2].pubkey(),
        );
        ixs.push(client::initialize_market(&keys, &payer.pubkey(), args));
        ok(send(
            &mut svm,
            &payer,
            &ixs,
            &[&authority, &kps[0], &kps[1], &kps[2]],
        ));
        Self {
            svm,
            payer,
            authority,
            mint_authority,
            keys,
            args,
        }
    }

    pub fn new() -> Self {
        Self::with_programs(DEFAULT_ARGS, SPL_TOKEN, SPL_TOKEN)
    }

    /// A trader with an open-orders account, wallet balances, and
    /// `base`/`quote` atoms already deposited.
    pub fn trader(&mut self, base: u64, quote: u64) -> Trader {
        let t = self.wallet(base, quote);
        ok(self.send(
            &[client::create_open_orders(
                &self.keys,
                &self.payer.pubkey(),
                &t.key(),
            )],
            &[&t.kp],
        ));
        if base > 0 || quote > 0 {
            ok(self.send(
                &[client::deposit(
                    &self.keys,
                    &t.key(),
                    &t.base,
                    &t.quote,
                    base,
                    quote,
                )],
                &[&t.kp],
            ));
        }
        t
    }

    /// A trader with funded token accounts but no open-orders account.
    pub fn wallet(&mut self, base: u64, quote: u64) -> Trader {
        let kp = Keypair::new();
        self.svm.airdrop(&kp.pubkey(), 10_000_000_000).unwrap();
        let (bp, qp) = (self.keys.base_token_program, self.keys.quote_token_program);
        let (bm, qm) = (self.keys.base_mint, self.keys.quote_mint);
        let base_acct = create_token_account(&mut self.svm, &self.payer, &bm, &kp.pubkey(), bp);
        let quote_acct = create_token_account(&mut self.svm, &self.payer, &qm, &kp.pubkey(), qp);
        if base > 0 {
            mint_to(
                &mut self.svm,
                &self.payer,
                &bm,
                &base_acct,
                &self.mint_authority,
                base,
                bp,
            );
        }
        if quote > 0 {
            mint_to(
                &mut self.svm,
                &self.payer,
                &qm,
                &quote_acct,
                &self.mint_authority,
                quote,
                qp,
            );
        }
        Trader {
            kp,
            base: base_acct,
            quote: quote_acct,
        }
    }

    pub fn send(&mut self, ixs: &[Instruction], extra: &[&Keypair]) -> TxResult {
        send(&mut self.svm, &self.payer, ixs, extra)
    }

    pub fn place(&mut self, t: &Trader, args: PlaceOrderArgs) -> TxResult {
        let ix = client::place_order(&self.keys, &t.key(), args);
        self.send(&[ix], &[&t.kp])
    }

    /// Drains the event queue, supplying every account it needs.
    pub fn crank(&mut self) -> u64 {
        let mut cu = 0;
        loop {
            let eq = self.event_queue();
            if eq.queue.is_empty() {
                return cu;
            }
            let accounts = client::crank_accounts(&eq.queue, 16);
            let ix = client::consume_events(&self.keys, &accounts, 16);
            cu += ok(self.send(&[ix], &[])).compute_units_consumed;
        }
    }

    fn data(&self, key: &Pubkey) -> Vec<u8> {
        self.svm.get_account(key).expect("account exists").data
    }

    pub fn market(&self) -> Market {
        Market::try_deserialize(&mut self.data(&self.keys.market).as_slice()).unwrap()
    }

    pub fn open_orders(&self, owner: &Pubkey) -> OpenOrders {
        let data = self.data(&self.keys.open_orders(owner));
        bytemuck::pod_read_unaligned(&data[8..8 + core::mem::size_of::<OpenOrders>()])
    }

    pub fn book(&self, side: SideArg) -> Box<BookSide> {
        let key = match side {
            SideArg::Bid => self.keys.bids,
            SideArg::Ask => self.keys.asks,
        };
        let data = self.data(&key);
        let mut b: Box<BookSide> = bytemuck::zeroed_box();
        bytemuck::bytes_of_mut(&mut *b)
            .copy_from_slice(&data[8..8 + core::mem::size_of::<BookSide>()]);
        b
    }

    pub fn event_queue(&self) -> Box<EventQueueAccount> {
        let data = self.data(&self.keys.event_queue);
        let mut q: Box<EventQueueAccount> = bytemuck::zeroed_box();
        bytemuck::bytes_of_mut(&mut *q)
            .copy_from_slice(&data[8..8 + core::mem::size_of::<EventQueueAccount>()]);
        q
    }

    pub fn vault_balances(&self) -> (u64, u64) {
        (
            token_balance(&self.svm, &self.keys.base_vault),
            token_balance(&self.svm, &self.keys.quote_vault),
        )
    }

    /// After a full crank: vault balances equal the sum of every trader's
    /// open-orders balances plus accrued fees.
    pub fn assert_conserved(&self, traders: &[&Trader]) {
        let (mut base, mut quote) = (0u64, 0u64);
        for t in traders {
            let oo = self.open_orders(&t.key());
            base += oo.state.base_free + oo.state.base_locked;
            quote += oo.state.quote_free + oo.state.quote_locked;
        }
        let (vb, vq) = self.vault_balances();
        assert_eq!(vb, base, "base vault != sum of open orders");
        assert_eq!(
            vq,
            quote + self.market().fees_accrued,
            "quote vault != open orders + fees"
        );
    }
}

pub fn limit(side: SideArg, price: u64, lots: u64) -> PlaceOrderArgs {
    PlaceOrderArgs {
        side,
        limit_price: price,
        max_base_lots: lots,
        order_type: OrderTypeArg::Limit,
        self_trade: SelfTradeArg::CancelResting,
        client_order_id: price ^ (lots << 32),
        max_fills: 16,
    }
}

pub fn with_type(mut a: PlaceOrderArgs, t: OrderTypeArg) -> PlaceOrderArgs {
    a.order_type = t;
    a
}

/// Indexed (self-CPI) events emitted by a successful transaction, in order.
///
/// Test transactions only invoke this program and the token programs, whose
/// instruction data never starts with Anchor's event tag, so matching on the
/// tag alone is enough here. The indexer also checks the program id.
pub fn indexed_events(meta: &TransactionMetadata) -> Vec<ferrox_client::events::IndexedEvent> {
    meta.inner_instructions
        .iter()
        .flatten()
        .filter_map(|ix| ferrox_client::events::decode_event_ix(&ix.instruction.data).unwrap())
        .collect()
}

/// The single `OrderPlaced` event of a `place_order` transaction.
pub fn order_placed(meta: &TransactionMetadata) -> ferrox_client::events::OrderPlaced {
    let mut placed = indexed_events(meta).into_iter().filter_map(|e| match e {
        ferrox_client::events::IndexedEvent::OrderPlaced(p) => Some(p),
        _ => None,
    });
    let first = placed.next().expect("an OrderPlaced event");
    assert!(placed.next().is_none(), "exactly one OrderPlaced");
    first
}
