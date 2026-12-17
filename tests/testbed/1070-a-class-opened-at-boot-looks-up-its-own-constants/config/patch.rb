Rails.application.config.to_prepare do
  class Post
    module Auditing
      def title = :nested_auditing
    end
    prepend Auditing
  end

  class Plain
    prepend(Module.new { def title = :anon })
  end

  Billing::Invoice.class_eval do
    prepend Auditing
  end
end
