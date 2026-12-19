class User
  def self.build; new; end
end

User.build
User.param(:x)
