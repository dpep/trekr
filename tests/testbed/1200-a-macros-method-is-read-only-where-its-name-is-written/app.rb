class Account < ApplicationRecord
  METHODS = [:where].freeze
  has_many :category_users, dependent: :destroy
  enum :tier, { bronze: 0, silver: 1 }, suffix: :level
  alias older_size size
  define_method(:dyn) { 1 }
  delegate(*METHODS, to: :all)

  def size
    bronze_level?
  end
end
