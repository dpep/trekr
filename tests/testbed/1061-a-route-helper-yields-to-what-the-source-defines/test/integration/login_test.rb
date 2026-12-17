class LoginTest < ActionDispatch::IntegrationTest
  test "in" do
    get login_path
  end

  def self.paths
    [1].map { login_path }
  end
end
