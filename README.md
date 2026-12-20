# ansible-playbook

Tập hợp các Ansible playbook. Mỗi thư mục là một playbook độc lập, có `ansible.cfg`, inventory và README riêng.

| Thư mục | Nội dung | OS |
|---|---|---|
| [`postgresql/`](postgresql/) | PostgreSQL 18 HA 3 node: Patroni (Raft), HAProxy, Keepalived | Ubuntu 26.04 |
| [`oracle-rac/`](oracle-rac/) | Oracle RAC 19c 2 node trên ASM, cài silent bằng response file | Oracle Linux 8 / RHEL 8 |
| [`powermenu-rs/`](powermenu-rs/) | Không phải playbook: PowerMenu viết lại bằng Rust (Priority, Transparency, Always On Top, Minimize To Tray trong system menu) | Windows 10/11 |

Chạy một playbook:

```bash
cd <thư-mục>
ansible-playbook site.yml
```
