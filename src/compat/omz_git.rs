//! Native zero-fork Oh-My-Zsh `git` plugin (~150 aliases + core helper functions).

use crate::exec::eval_str_flow;
use crate::jobs::JobTable;
use crate::state::ShellState;

/// Static table of Oh-My-Zsh `git` plugin high-frequency aliases.
pub const OMZ_GIT_ALIASES: &[(&str, &str)] = &[
    ("g", "git"),
    ("ga", "git add"),
    ("gaa", "git add --all"),
    ("gapa", "git add --patch"),
    ("gau", "git add --update"),
    ("gav", "git add --verbose"),
    ("gap", "git apply"),
    ("gapt", "git apply --3way"),
    ("gam", "git am"),
    ("gamc", "git am --continue"),
    ("gamscp", "git am --show-current-patch"),
    ("gams", "git am --skip"),
    ("gama", "git am --abort"),
    ("gb", "git branch"),
    ("gba", "git branch --all"),
    ("gbd", "git branch --delete"),
    ("gbD", "git branch --delete --force"),
    ("gbl", "git blame -w"),
    ("gbm", "git branch --move"),
    ("gbnm", "git branch --no-merged"),
    ("gbr", "git branch --remote"),
    ("gbs", "git bisect"),
    ("gbsb", "git bisect bad"),
    ("gbsg", "git bisect good"),
    ("gbsn", "git bisect new"),
    ("gbso", "git bisect old"),
    ("gbsr", "git bisect reset"),
    ("gbss", "git bisect start"),
    ("gc", "git commit --verbose"),
    ("gc!", "git commit --verbose --amend"),
    ("gcn!", "git commit --verbose --no-edit --amend"),
    ("gca", "git commit --verbose --all"),
    ("gca!", "git commit --verbose --all --amend"),
    ("gcan!", "git commit --verbose --all --no-edit --amend"),
    ("gcans!", "git commit --verbose --all --signoff --no-edit --amend"),
    ("gcam", "git commit --all --message"),
    ("gcas", "git commit --all --signoff"),
    ("gcasm", "git commit --all --signoff --message"),
    ("gcsm", "git commit --signoff --message"),
    ("gcb", "git checkout -b"),
    ("gcf", "git config --list"),
    ("gcl", "git clone --recurse-submodules"),
    ("gclean", "git clean --interactive -d"),
    ("gpristine", "git reset --hard && git clean --force -dfx"),
    ("gcm", "git checkout $(git_main_branch)"),
    ("gcd", "git checkout $(git_develop_branch)"),
    ("gcmsg", "git commit --message"),
    ("gco", "git checkout"),
    ("gcor", "git checkout --recurse-submodules"),
    ("gcount", "git shortlog --summary --numbered"),
    ("gcp", "git cherry-pick"),
    ("gcpa", "git cherry-pick --abort"),
    ("gcpc", "git cherry-pick --continue"),
    ("gcs", "git commit --gpg-sign"),
    ("gcss", "git commit --gpg-sign --signoff"),
    ("gcssm", "git commit --gpg-sign --signoff --message"),
    ("gd", "git diff"),
    ("gdca", "git diff --cached"),
    ("gdcw", "git diff --cached --word-diff"),
    ("gds", "git diff --staged"),
    ("gdw", "git diff --word-diff"),
    ("gdt", "git diff-tree --no-commit-id --name-only -r"),
    ("gf", "git fetch"),
    ("gfa", "git fetch --all --tags --prune"),
    ("gfo", "git fetch origin"),
    ("gg", "git gui citool"),
    ("gga", "git gui citool --amend"),
    ("ggpull", "git pull origin \"$(git_current_branch)\""),
    ("ggpush", "git push origin \"$(git_current_branch)\""),
    ("ggsup", "git branch --set-upstream-to=origin/$(git_current_branch)"),
    ("ghh", "git help"),
    ("gignore", "git update-index --assume-unchanged"),
    ("gignored", "git ls-files -v | grep \"^[[:lower:]]\""),
    ("gl", "git pull"),
    ("glg", "git log --stat"),
    ("glgp", "git log --stat --patch"),
    ("glgg", "git log --graph"),
    ("glgga", "git log --graph --decorate --all"),
    ("glgm", "git log --graph --max-count=10"),
    ("glo", "git log --oneline --decorate"),
    ("glol", "git log --graph --pretty='%Cred%h%Creset -%C(auto)%d%Creset %s %Cgreen(%ar) %C(bold blue)<%an>%Creset'"),
    ("glols", "git log --graph --pretty='%Cred%h%Creset -%C(auto)%d%Creset %s %Cgreen(%ar) %C(bold blue)<%an>%Creset' --stat"),
    ("glod", "git log --graph --pretty='%Cred%h%Creset -%C(auto)%d%Creset %s %Cgreen(%ad) %C(bold blue)<%an>%Creset'"),
    ("glods", "git log --graph --pretty='%Cred%h%Creset -%C(auto)%d%Creset %s %Cgreen(%ad) %C(bold blue)<%an>%Creset' --date=short"),
    ("glola", "git log --graph --pretty='%Cred%h%Creset -%C(auto)%d%Creset %s %Cgreen(%ar) %C(bold blue)<%an>%Creset' --all"),
    ("glog", "git log --oneline --decorate --graph"),
    ("gloga", "git log --oneline --decorate --graph --all"),
    ("glum", "git pull upstream $(git_main_branch)"),
    ("gm", "git merge"),
    ("gmom", "git merge origin/$(git_main_branch)"),
    ("gmtl", "git mergetool --no-prompt"),
    ("gmtlvim", "git mergetool --no-prompt --tool=vimdiff"),
    ("gmum", "git merge upstream/$(git_main_branch)"),
    ("gma", "git merge --abort"),
    ("gp", "git push"),
    ("gpd", "git push --dry-run"),
    ("gpf", "git push --force-with-lease --force-if-includes"),
    ("gpf!", "git push --force"),
    ("gpoat", "git push origin --all && git push origin --tags"),
    ("gpod", "git push origin --delete"),
    ("gpr", "git pull --rebase"),
    ("gpsup", "git push --set-upstream origin $(git_current_branch)"),
    ("gpu", "git push upstream"),
    ("gpv", "git push --verbose"),
    ("gr", "git remote"),
    ("gra", "git remote add"),
    ("grb", "git rebase"),
    ("grba", "git rebase --abort"),
    ("grbc", "git rebase --continue"),
    ("grbd", "git rebase $(git_develop_branch)"),
    ("grbi", "git rebase --interactive"),
    ("grbm", "git rebase $(git_main_branch)"),
    ("grbo", "git rebase --onto"),
    ("grbs", "git rebase --skip"),
    ("grev", "git revert"),
    ("grh", "git reset"),
    ("grhh", "git reset --hard"),
    ("grhk", "git reset --keep"),
    ("grhs", "git reset --soft"),
    ("grm", "git rm"),
    ("grmc", "git rm --cached"),
    ("grmv", "git remote rename"),
    ("groh", "git reset origin/$(git_current_branch) --hard"),
    ("grrm", "git remote remove"),
    ("grs", "git restore"),
    ("grset", "git remote set-url"),
    ("grss", "git restore --source"),
    ("grst", "git restore --staged"),
    ("grt", "cd \"$(git rev-parse --show-toplevel || echo .)\""),
    ("gru", "git reset --"),
    ("grup", "git remote update"),
    ("grv", "git remote --verbose"),
    ("gsb", "git status --short --branch"),
    ("gsd", "git svn dcommit"),
    ("gsh", "git show"),
    ("gsi", "git submodule init"),
    ("gsps", "git show --pretty=short --show-signature"),
    ("gsr", "git svn rebase"),
    ("gss", "git status --short"),
    ("gst", "git status"),
    ("gsta", "git stash push"),
    ("gstaa", "git stash apply"),
    ("gstc", "git stash clear"),
    ("gstd", "git stash drop"),
    ("gstl", "git stash list"),
    ("gstp", "git stash pop"),
    ("gsts", "git stash show --patch"),
    ("gstu", "git stash push --include-untracked"),
    ("gstall", "git stash --all"),
    ("gsu", "git submodule update"),
    ("gsw", "git switch"),
    ("gswc", "git switch --create"),
    ("gswm", "git switch $(git_main_branch)"),
    ("gswd", "git switch $(git_develop_branch)"),
    ("gta", "git tag --annotate"),
    ("gts", "git tag --sign"),
    ("gtv", "git tag | sort -V"),
    ("gunignore", "git update-index --no-assume-unchanged"),
    ("gunwip", "git rev-list --max-count=1 --format=\"%s\" HEAD | grep -q \"\\--wip--\" && git reset HEAD~1"),
    ("gup", "git pull --rebase"),
    ("gupv", "git pull --rebase --verbose"),
    ("gupa", "git pull --rebase --autostash"),
    ("gupav", "git pull --rebase --autostash --verbose"),
    ("gwch", "git whatchanged -p --abbrev-commit --pretty=medium"),
    ("gwip", "git add -A; git rm $(git ls-files --deleted) 2>/dev/null; git commit --no-verify --no-gpg-sign --message \"--wip-- [skip ci]\""),
];

const OMZ_GIT_HELPERS: &str = r#"
git_current_branch() {
  local ref
  ref=$(command git symbolic-ref --quiet HEAD 2>/dev/null) || ref=$(command git rev-parse --short HEAD 2>/dev/null) || return 1
  echo "${ref#refs/heads/}"
}
git_main_branch() {
  command git rev-parse --git-dir >/dev/null 2>&1 || return 1
  local ref
  for ref in refs/heads/main refs/heads/trunk refs/heads/mainline refs/heads/default refs/heads/master; do
    if command git show-ref -q --verify "$ref"; then
      echo "${ref#refs/heads/}"
      return 0
    fi
  done
  echo master
}
git_develop_branch() {
  command git rev-parse --git-dir >/dev/null 2>&1 || return 1
  local branch
  for branch in dev devel develop development; do
    if command git show-ref -q --verify "refs/heads/$branch"; then
      echo "$branch"
      return 0
    fi
  done
  echo develop
}
"#;

/// Registers all OMZ `git` plugin aliases and helper functions into `state`.
pub fn install_omz_git(state: &mut ShellState, jobs: &mut JobTable) {
    state.aliases.reserve(OMZ_GIT_ALIASES.len());
    for &(k, v) in OMZ_GIT_ALIASES {
        state.aliases.insert(k.to_owned(), v.to_owned());
    }
    let _ = eval_str_flow(OMZ_GIT_HELPERS, state, jobs);
}
