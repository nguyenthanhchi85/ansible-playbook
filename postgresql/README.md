# Ansible: PostgreSQL HA 3 node với Patroni (Raft) trên Ubuntu 26.04

Playbook dựng cụm PostgreSQL 18 gồm 3 node. Patroni quản lý failover, dùng **Raft tích hợp sẵn** (pysyncobj) làm DCS, nên không cần etcd hay Consul.
HAProxy (mặc định bật) định tuyến kết nối tới primary hoặc replica. Keepalived (mặc định tắt) cung cấp VIP.

```
             ứng dụng
                │
        VIP 10.0.0.10 (keepalived, tuỳ chọn)
                │
   ┌────────────┼────────────┐
 pg-node1     pg-node2     pg-node3
 HAProxy :5000 (rw) / :5001 (ro) / :7000 (stats)
 Patroni REST :8008  ── Raft :5010 ──  (quorum 2/3)
 PostgreSQL 18 :5432 (1 primary + 2 replica streaming)
```

## Yêu cầu

- 3 máy Ubuntu 26.04, truy cập SSH và sudo được
- Máy điều khiển có Ansible (gói `ansible`, bao gồm `community.general` và `ansible.posix`), hoặc `ansible-core` kèm `ansible-galaxy collection install -r requirements.yml`
- Các gói lấy từ repo Ubuntu: `postgresql-18`, `patroni` (4.1), `python3-pysyncobj`, `haproxy`, `keepalived`

## Cấu trúc

| Đường dẫn | Nội dung |
|---|---|
| `inventory/hosts.yml` | 3 node, `ansible_host` phải là IP |
| `group_vars/all.yml` | Toàn bộ biến: phiên bản, tham số PostgreSQL, mật khẩu, HAProxy, VIP, firewall |
| `site.yml` | Playbook chính |
| `roles/common` | Gói cơ bản, chrony, `/etc/hosts`, sysctl, UFW (tuỳ chọn) |
| `roles/postgresql` | Cài PostgreSQL 18, không cho apt tạo cluster mặc định, tắt service `postgresql` |
| `roles/patroni` | Cài Patroni + pysyncobj, ghi `/etc/patroni/config.yml`, khởi động và chờ cụm có leader |
| `roles/haproxy` | Cổng 5000 tới primary, 5001 tới replica (health check qua REST API Patroni) |
| `roles/keepalived` | VIP trôi giữa các node có HAProxy đang chạy |

## Cách dùng

1. Sửa IP và user SSH trong `inventory/hosts.yml`.
2. Sửa `group_vars/all.yml`, nhất là các mật khẩu `CHANGE_ME` (playbook sẽ dừng nếu chưa đổi) và `postgresql_allowed_cidrs`. Nên mã hoá mật khẩu:
   ```bash
   ansible-vault encrypt_string 'MatKhauManh' --name 'patroni_superuser_password'
   ```
3. Chạy:
   ```bash
   ansible all -m ping
   ansible-playbook site.yml            # thêm --ask-vault-pass nếu dùng vault
   ```

Patroni được khởi động trên cả 3 node cùng lúc, vì Raft cần quorum 2/3 mới bầu được leader. Cuối playbook in ra kết quả `patronictl list`.

## Vận hành

```bash
sudo -iu postgres patronictl -c /etc/patroni/config.yml list
sudo -iu postgres patronictl -c /etc/patroni/config.yml switchover
sudo -iu postgres patronictl -c /etc/patroni/config.yml edit-config   # đổi tham số PostgreSQL toàn cụm
curl -s http://10.0.0.11:8008/cluster | jq
```

Chuỗi kết nối cho ứng dụng:
- Qua HAProxy/VIP: `host=10.0.0.10 port=5000` (ghi), `port=5001` (đọc)
- Không dùng HAProxy: `postgresql://10.0.0.11,10.0.0.12,10.0.0.13:5432/db?target_session_attrs=read-write`

## Lưu ý

- `postgresql_parameters` trong `group_vars` chỉ được dùng **lúc bootstrap** (ghi vào DCS). Sau khi cụm đã chạy, đổi tham số bằng `patronictl edit-config`.
- Raft chịu được mất 1 trong 3 node. Mất 2 node thì cụm không còn quorum, và primary sẽ tự hạ xuống read-only để tránh split-brain.
- Patroni đã đánh dấu Raft là *deprecated* và khuyến nghị etcd cho môi trường lớn. Raft vẫn có trong Patroni 4.1 (bản Ubuntu 26.04) và 5.0.
- Bật `patroni_watchdog_enabled: true` để dùng softdog, giúp tránh split-brain khi node bị treo.
- Đặt `firewall_enabled: true` để playbook cấu hình UFW (22, 5432, 8008, 5010, 5000/5001/7000, VRRP).
