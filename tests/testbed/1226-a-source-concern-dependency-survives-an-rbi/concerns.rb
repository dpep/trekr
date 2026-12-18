module Api
  extend ActiveSupport::Concern

  module ClassMethods
    def limit; end
  end
end

module Admin
  extend ActiveSupport::Concern
  include Api

  module ClassMethods
    def limit; end
  end
end

class Console
  include Admin

  def self.run
    limit
  end
end
