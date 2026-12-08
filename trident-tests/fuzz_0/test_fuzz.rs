use anchor_lang::{system_program, AccountDeserialize, InstructionData, ToAccountMetas};
use rwa_control::{accounts, instruction, state, ID};
use solana_sdk::{program_option::COption, program_pack::Pack, rent::Rent};
use spl_token::state::{Account as TokenAccount, AccountState, Mint};
use trident_fuzz::fuzzing::*;

const CAP: u64 = 250;
const PROJECT_CAP: u64 = 400;
const DEPOSIT: u64 = 1_000;
const DELAY: u64 = 4;

#[derive(FuzzTestMethods)]
struct FuzzTest {
    trident: Trident,
    requester: Pubkey,
    approver: Pubkey,
    executor: Pubkey,
    project: Pubkey,
    payment_mint: Pubkey,
    vault: Pubkey,
    vault_authority: Pubkey,
    recipients: [Pubkey; 2],
    fuzz_accounts: PaymentState,
    slot: u64,
}

#[derive(Default)]
struct PaymentState {
    used: [u64; 2],
    sequence: u64,
}

#[flow_executor]
impl FuzzTest {
    fn new() -> Self {
        Self {
            trident: Trident::default(),
            requester: Pubkey::default(),
            approver: Pubkey::default(),
            executor: Pubkey::default(),
            project: Pubkey::default(),
            payment_mint: Pubkey::default(),
            vault: Pubkey::default(),
            vault_authority: Pubkey::default(),
            recipients: [Pubkey::default(); 2],
            fuzz_accounts: PaymentState::default(),
            slot: 0,
        }
    }

    #[init]
    fn initialize(&mut self) {
        self.slot = 10;
        self.trident.warp_to_slot(self.slot);
        // Valid local Ed25519 addresses, stable across iterations of the fuzz seed.
        self.requester = fixture_signer(1);
        self.approver = fixture_signer(2);
        self.executor = fixture_signer(3);
        let auditor = fixture_signer(4);
        let payer = self.trident.payer().pubkey();
        self.trident.airdrop(&self.requester, LAMPORTS_PER_SOL);
        self.trident.airdrop(&self.approver, LAMPORTS_PER_SOL);
        self.trident.airdrop(&self.executor, LAMPORTS_PER_SOL);
        let project_id = [42; 32];
        self.project = Pubkey::find_program_address(
            &[state::PROJECT_SEED, self.requester.as_ref(), &project_id],
            &ID,
        )
        .0;
        let mint_authority = project_pda(state::MINT_AUTHORITY_SEED, self.project);
        self.vault_authority = project_pda(state::VAULT_AUTHORITY_SEED, self.project);
        self.vault = project_pda(state::VAULT_SEED, self.project);
        let rwa_mint = self.trident.random_pubkey();
        self.payment_mint = self.trident.random_pubkey();
        self.recipients = [self.trident.random_pubkey(), self.trident.random_pubkey()];
        for (mint, authority) in [(rwa_mint, mint_authority), (self.payment_mint, payer)] {
            set_token_state(
                &mut self.trident,
                mint,
                Mint {
                    mint_authority: COption::Some(authority),
                    is_initialized: true,
                    ..Mint::default()
                },
            );
        }
        for address in self.recipients {
            set_token_state(
                &mut self.trident,
                address,
                TokenAccount {
                    mint: self.payment_mint,
                    owner: payer,
                    state: AccountState::Initialized,
                    ..TokenAccount::default()
                },
            );
        }
        let initialize = control_ix(
            accounts::InitializeProject {
                project: self.project,
                requester: self.requester,
                rwa_mint,
                payment_mint: self.payment_mint,
                vault: self.vault,
                mint_authority,
                vault_authority: self.vault_authority,
                installation_recipient: self.recipients[0],
                metering_recipient: self.recipients[1],
                token_program: spl_token::ID,
                system_program: system_program::ID,
            },
            instruction::InitializeProject {
                args: state::InitializeProjectArgs {
                    project_id,
                    approver: self.approver,
                    executor: self.executor,
                    auditor,
                    project_cap: PROJECT_CAP,
                    installation_cap: CAP,
                    metering_cap: CAP,
                    delay_slots: DELAY,
                },
            },
        );
        success(&mut self.trident, initialize, "Initialize project");
        let fund = spl_token::instruction::mint_to_checked(
            &spl_token::ID,
            &self.payment_mint,
            &self.vault,
            &payer,
            &[],
            DEPOSIT,
            0,
        )
        .unwrap();
        success(&mut self.trident, fund, "Fund vault");
    }

    #[flow]
    fn settle(&mut self) {
        let category: u8 = self.trident.random_from_range(0..2);
        let index = usize::from(category);
        let amount = self.trident.random_from_range(1..=CAP + 10);
        let variant: u8 = self.trident.random_from_range(0..8);
        self.fuzz_accounts.sequence += 1;
        let mut id = [0; 32];
        id[..8].copy_from_slice(&self.fuzz_accounts.sequence.to_le_bytes());
        let approval =
            Pubkey::find_program_address(&[state::PAYMENT_SEED, self.project.as_ref(), &id], &ID).0;
        let recipient = self.recipients[index];
        let proposal = control_ix(
            accounts::ProposePayment {
                project: self.project,
                payment_approval: approval,
                proposer: self.requester,
                payment_mint: self.payment_mint,
                recipient,
                system_program: system_program::ID,
            },
            instruction::ProposePayment {
                id,
                document_hash: [1; 32],
                amount,
                expires_at_slot: self.slot + 100,
                category,
            },
        );
        success(&mut self.trident, proposal, "Propose payment");
        self.slot += 1;
        self.trident.warp_to_slot(self.slot);
        let approve = control_ix(
            accounts::ApprovePayment {
                project: self.project,
                payment_approval: approval,
                approver: self.approver,
            },
            instruction::ApprovePayment {},
        );
        success(&mut self.trident, approve, "Approve payment");
        let mut payment = control_ix(
            accounts::Pay {
                project: self.project,
                payment_approval: approval,
                executor: self.executor,
                payment_mint: self.payment_mint,
                vault: self.vault,
                recipient,
                vault_authority: self.vault_authority,
                token_program: spl_token::ID,
            },
            instruction::Pay { amount },
        );
        let category_cap_reached = self.fuzz_accounts.used[index] + amount > CAP;
        let project_cap_reached = self.fuzz_accounts.used.iter().sum::<u64>() + amount > PROJECT_CAP;
        let expected_error = match variant {
            0 => Some(Control::ExecutionDelay),
            1 => {
                payment.accounts[5].pubkey = self.recipients[1 - index];
                Some(Control::RecipientMismatch)
            }
            2 => {
                payment.accounts[2].is_signer = false;
                Some(Control::MissingSigner)
            }
            3 => {
                payment.data = instruction::Pay { amount: amount + 1 }.data();
                Some(Control::AmountMismatch)
            }
            4 => {
                payment.accounts[4].pubkey = self.recipients[1 - index];
                Some(Control::InvalidVault)
            }
            _ if category_cap_reached => Some(Control::CategoryCapExceeded),
            _ if project_cap_reached => Some(Control::ProjectCapExceeded),
            _ => None,
        };
        if variant != 0 {
            self.slot += DELAY;
            self.trident.warp_to_slot(self.slot);
        }
        let result = self
            .trident
            .process_transaction(&[payment.clone()], Some("Pay"));
        if let Some(reason) = expected_error {
            assert_eq!(
                result.get_custom_error_code(),
                Some(reason.code()),
                "{}",
                result.logs()
            );
        } else {
            assert!(result.is_success(), "{}", result.logs());
            self.fuzz_accounts.used[index] += amount;
            let repeated = self
                .trident
                .process_transaction(&[payment], Some("Previously consumed payment"));
            assert_eq!(
                repeated.get_custom_error_code(),
                Some(Control::ApprovalConsumed.code()),
                "{}",
                repeated.logs()
            );
        }
        let payment_account = self.trident.get_account(&approval);
        let record = state::PaymentApproval::try_deserialize(&mut payment_account.data()).unwrap();
        assert_eq!(
            record.body.status,
            if expected_error.is_some() {
                state::ApprovalStatus::Approved
            } else {
                state::ApprovalStatus::Consumed
            }
        );
        self.check_balances();
    }
}

#[derive(Clone, Copy)]
enum Control {
    MissingSigner,
    ExecutionDelay,
    RecipientMismatch,
    AmountMismatch,
    InvalidVault,
    CategoryCapExceeded,
    ProjectCapExceeded,
    ApprovalConsumed,
}

impl Control {
    fn code(self) -> u32 {
        use rwa_control::error::ControlError;
        match self {
            Self::MissingSigner => anchor_lang::error::ErrorCode::AccountNotSigner as u32,
            Self::ExecutionDelay => ControlError::ExecutionDelay.into(),
            Self::RecipientMismatch => ControlError::RecipientMismatch.into(),
            Self::AmountMismatch => ControlError::AmountMismatch.into(),
            Self::InvalidVault => ControlError::InvalidVault.into(),
            Self::CategoryCapExceeded => ControlError::CategoryCapExceeded.into(),
            Self::ProjectCapExceeded => ControlError::ProjectCapExceeded.into(),
            Self::ApprovalConsumed => ControlError::ApprovalConsumed.into(),
        }
    }
}

impl FuzzTest {
    fn check_balances(&mut self) {
        let project_account = self.trident.get_account(&self.project);
        let project = state::Project::try_deserialize(&mut project_account.data()).unwrap();
        let used = self.fuzz_accounts.used;
        let used_total = used.iter().sum::<u64>();
        assert_eq!(project.project_used, used_total);
        assert_eq!(project.categories[0].used, used[0]);
        assert_eq!(project.categories[1].used, used[1]);
        assert_eq!(
            read_token_balance(&mut self.trident, self.vault),
            DEPOSIT - used_total
        );
        for (recipient, amount) in self.recipients.into_iter().zip(used) {
            assert_eq!(read_token_balance(&mut self.trident, recipient), amount);
        }
    }
}

fn fixture_signer(byte: u8) -> Pubkey {
    solana_sdk::signature::keypair_from_seed(&[byte; 32])
        .unwrap()
        .pubkey()
}

fn set_token_state<T: Pack>(trident: &mut Trident, address: Pubkey, state: T) {
    let mut account = AccountSharedData::new(
        Rent::default().minimum_balance(T::LEN),
        T::LEN,
        &spl_token::ID,
    );
    T::pack(state, account.data_as_mut_slice()).unwrap();
    trident.set_account_custom(&address, &account);
}

fn read_token_balance(trident: &mut Trident, address: Pubkey) -> u64 {
    TokenAccount::unpack(trident.get_account(&address).data())
        .unwrap()
        .amount
}

fn project_pda(seed: &[u8], project: Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[seed, project.as_ref()], &ID).0
}

fn control_ix(accounts: impl ToAccountMetas, instruction: impl InstructionData) -> Instruction {
    Instruction {
        program_id: ID,
        accounts: accounts.to_account_metas(None),
        data: instruction.data(),
    }
}

fn success(trident: &mut Trident, instruction: Instruction, name: &str) {
    let result = trident.process_transaction(&[instruction], Some(name));
    assert!(result.is_success(), "{name}: {}", result.logs());
}

fn main() {
    let iterations = std::env::var("TRIDENT_ITERATIONS")
        .map_or(Ok(64), |value| value.parse::<u64>())
        .expect("TRIDENT_ITERATIONS must be an integer");
    assert!(iterations > 0);
    FuzzTest::fuzz(iterations, 16);
}
